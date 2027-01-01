// @vitest-environment jsdom
// The Memory route over a mocked list: what a row says and does, the filters and lenses in the address, the small windows
// behind "...", and the view behind "How memory works". The question on top has its own file
// (components/memory/MemoryCheck.dom.test.tsx), and so has the list that loads page by page (memory.paging.dom.test.tsx).
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, useLocation } from "react-router-dom";
import Memory from "./memory";
import ConfirmProvider from "../components/ConfirmProvider";
import { useMemories, type UseMemories } from "../hooks/useMemories";
import { RECALL_CAP } from "../lib/memoryCount";
import { installMemStorage } from "../lib/memStorage.testutil";
import {
  fetchKbs,
  fetchMemoryGroups,
  fetchMemoryLinks,
  fetchMemoryTriage,
  fetchProposals,
  fetchSetAsideMemories,
  forgetMemory,
  pinMemory,
  patchMemorySalience,
  setMemoryLinks,
  setMemoryPolicy,
  type RecallHit,
} from "../api/client";

// PH2-TRIAGE-A: `useIsMobile` is switchable per test (default: desktop, so every case below is byte-for-byte the
// desktop route).
const phone = vi.hoisted(() => ({ on: false }));
vi.mock("../hooks/useIsMobile", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../hooks/useIsMobile")>();
  return { ...actual, useIsMobile: () => phone.on };
});

// Partial mock: only `useMemories` is stubbed — CT-E4's widened provenance
// gate opens the REAL ProvenanceThread from this route, which reads the
// module's other hooks (useMemoryRecalledBy/useMemoryLineage); they run for
// real against the mocked api/client fetches below.
vi.mock("../hooks/useMemories", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../hooks/useMemories")>();
  return {
    ...actual,
    useMemories: vi.fn(),
  };
});

vi.mock("../api/client", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../api/client")>();
  return {
    ...actual,
    patchMemorySalience: vi.fn(),
    pinMemory: vi.fn(async () => undefined),
    unpinMemory: vi.fn(async () => undefined),
    fetchKbs: vi.fn(async () => []),
    forgetMemory: vi.fn(async () => undefined),
    fetchMemoryPolicy: vi.fn(async () => ({ policy: "balanced" as const, drop_threshold: 0.15 })),
    setMemoryPolicy: vi.fn(),
    fetchMemoryLinks: vi.fn(async () => ({ global: true, linked_kbs: [] })),
    setMemoryLinks: vi.fn(async (_kb: string, _id: string, body: unknown) => body),
    fetchMemoryTriage: vi.fn(async () => ({
      items: [],
      total: 0,
      scanned: 0,
      high_salience_threshold: 0.7,
      dormant_days: 60,
    })),
    fetchMemoryLineage: vi.fn(),
    fetchProposals: vi.fn(async () => ({ items: [], total: 0 })),
    fetchMemoryGroups: vi.fn(async () => ({ groups: [{ name: "*", total: 1, hits: [HIT] }], total: 1, ms: 1 })),
    // What Details asks by itself.
    fetchMemoryRecalledBy: vi.fn(async () => ({ rows: [] })),
    fetchSetAsideMemories: vi.fn(async () => ({ memories: [], total: 0 })),
    fetchCodeRefs: vi.fn(async () => ({ ref_count: 0, never_scanned: true, refs: [] })),
  };
});

// The route keeps its place in the list and the questions put off in browser storage.
beforeEach(() => void installMemStorage());

// jsdom lays nothing out, and only the rows near the window are drawn: the window is 768 px tall, a row 52.
beforeAll(() => {
  Object.defineProperty(Element.prototype, "clientHeight", { configurable: true, get: () => 800 });
  Object.defineProperty(HTMLElement.prototype, "offsetHeight", {
    configurable: true,
    get(this: HTMLElement) {
      return this.dataset.index === undefined ? 0 : 52;
    },
  });
  vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
});

// jsdom's <dialog> doesn't implement showModal() in every version this repo
// might run under (Details and the other windows are native <dialog>s).
beforeAll(() => {
  if (!HTMLDialogElement.prototype.showModal) {
    HTMLDialogElement.prototype.showModal = function (this: HTMLDialogElement) {
      this.open = true;
    };
  } else {
    vi.spyOn(HTMLDialogElement.prototype, "showModal").mockImplementation(function (
      this: HTMLDialogElement,
    ) {
      this.open = true;
    });
  }
});

const HIT: RecallHit = {
  id: "abc123abc123",
  kb: "mem",
  title: "Deploy pipeline",
  path: "/srv/mem/deploy.html",
  source_relative: "deploy.html",
  score: 0.5,
  salience: 0.42,
  pinned: false,
  global: true,
  linked_kbs: [],
  recall_count: 0,
  recall_used_count: 0,
  recall_weekly: [],
};

function renderMemory(initialEntries: string[] = ["/memory"]) {
  // retry: false — the CT-E4 dossier tests open ProvenanceThread inside
  // this route, whose UNMOCKED query lanes fail fast in jsdom; retrying
  // them would only leave timers running past cleanup.
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return render(
    <QueryClientProvider client={queryClient}>
      <ConfirmProvider>
        <MemoryRouter initialEntries={initialEntries}>
          <Memory />
          <Where />
        </MemoryRouter>
      </ConfirmProvider>
    </QueryClientProvider>,
  );
}

/** The address the route wrote. */
function Where() {
  const { pathname, search } = useLocation();
  return <output data-testid="where">{pathname + search}</output>;
}

function answer(over: Partial<UseMemories> = {}) {
  const hits = over.hits ?? [HIT];
  const value: UseMemories = {
    hits,
    loading: false,
    refreshing: false,
    error: null,
    refresh: vi.fn(),
    total: hits.length,
    hasMore: false,
    loadingMore: false,
    moreError: null,
    loadMore: vi.fn(),
    missing: [],
    ...over,
  };
  vi.mocked(useMemories).mockImplementation(() => value);
}

const many = (n: number): RecallHit[] =>
  Array.from({ length: n }, (_, i) => ({ ...HIT, id: `id-${i}`, title: `Fact ${i}` }));

/** One list; the bare page opens with the memories by project. */
const FLAT = "/memory?kb=notes";
const where = () => screen.getByTestId("where").textContent;
const row = (title: string) => screen.getByText(title).closest<HTMLElement>("[data-testid=memory-item]")!;
/** Opens the row's "..." and presses one of its lines. */
const choose = (title: string, id: string) => {
  fireEvent.click(within(row(title)).getByTestId("memory-more"));
  fireEvent.click(screen.getByTestId(`memory-act-${id}`));
};

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.clearAllMocks();
  phone.on = false;
});

describe("Memory route: a row", () => {
  it("says its age, how often agents got it, and that it is pinned; nothing else", () => {
    answer({
      hits: [
        { ...HIT, age_days: 3.4, recall_count: 18, pinned: true, summary: "the gloss" },
        { ...HIT, id: "b", title: "Never given", age_days: 0, global: false, linked_kbs: ["beta", "memory-alpha"] },
      ],
    });
    renderMemory([FLAT]);
    const facts = screen.getAllByTestId("memory-meta").map((e) => e.textContent);
    expect(facts).toEqual(["3 days ago \u00b7 given to agents 18 times \u00b7 pinned", "today \u00b7 not given yet \u00b7 for alpha, beta"]);
    expect(screen.queryByText("the gloss")).toBeNull();
  });

  it("of one session claims no count: that answer carries none", () => {
    answer({ hits: [{ ...HIT, age_days: 2 }] });
    renderMemory(["/memory?session=abc"]);
    expect(screen.getByTestId("memory-meta").textContent).toBe("2 days ago");
  });

  it("is pinned from its menu at once, and is as before when the daemon refuses", async () => {
    answer();
    renderMemory([FLAT]);
    vi.mocked(pinMemory).mockRejectedValueOnce(new Error("403"));
    choose("Deploy pipeline", "pin");
    expect(pinMemory).toHaveBeenCalledWith("mem", HIT.id);
    expect(screen.getByTestId("memory-meta").textContent).toContain("pinned");
    await waitFor(() => expect(screen.getByTestId("memory-meta").textContent).not.toContain("pinned"));
  });

  it("is forgotten only after a yes", async () => {
    const refresh = vi.fn();
    answer({ refresh });
    renderMemory([FLAT]);
    choose("Deploy pipeline", "forget");
    expect(screen.getByText(/Claude and omp will no longer get it/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    await act(async () => {});
    expect(forgetMemory).not.toHaveBeenCalled();

    choose("Deploy pipeline", "forget");
    fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Forget" }));
    await waitFor(() => expect(refresh).toHaveBeenCalled());
    expect(forgetMemory).toHaveBeenCalledWith("mem", HIT.id);
  });

  it("opens its Details, also without a session that wrote it", async () => {
    answer();
    renderMemory([FLAT]);
    choose("Deploy pipeline", "details");
    const details = await screen.findByTestId("provenance-thread");
    expect(within(details).getByRole("heading", { name: "Details" })).toBeTruthy();
    expect(within(details).getByTestId("provenance-no-origin-session")).toBeTruthy();
  });

  it("leads to the session that wrote it, when there is one", () => {
    answer({ hits: [{ ...HIT, session_id: "s 1" }, { ...HIT, id: "b", title: "By hand" }] });
    renderMemory([FLAT]);
    fireEvent.click(within(row("By hand")).getByTestId("memory-more"));
    expect(screen.queryByTestId("memory-act-session")).toBeNull();
    choose("Deploy pipeline", "session");
    expect(where()).toBe("/sessions/s%201");
  });
});

describe("Memory route: what the owner set aside", () => {
  const said = (verdict: "useful" | "wrong" | "not_here", project?: string) => ({ verdict, project, by: "you", at: 1 });

  it("a row says it first, and useful says nothing", () => {
    answer({
      hits: [
        { ...HIT, age_days: 1, verdicts: [said("wrong")] },
        { ...HIT, id: "b", title: "Elsewhere", age_days: 1, verdicts: [said("not_here", "alpha")] },
        { ...HIT, id: "c", title: "Good", age_days: 1, verdicts: [said("useful")] },
      ],
    });
    renderMemory([FLAT]);
    const facts = screen.getAllByTestId("memory-meta").map((e) => e.textContent);
    expect(facts).toEqual([
      "set aside \u00b7 yesterday \u00b7 not given yet",
      "set aside in alpha \u00b7 yesterday \u00b7 not given yet",
      "yesterday \u00b7 not given yet",
    ]);
  });

  it("the line that counts the memories leads to them, only when there are some", async () => {
    answer();
    renderMemory([FLAT]);
    await act(async () => void (await new Promise((r) => setTimeout(r, 0))));
    expect(screen.queryByTestId("memory-set-aside-door")).toBeNull();
    cleanup();

    vi.mocked(fetchSetAsideMemories).mockResolvedValueOnce({ memories: [], total: 3 });
    renderMemory([FLAT]);
    const door = await screen.findByTestId("memory-set-aside-door");
    expect(door.textContent).toBe("Set aside: 3");
    fireEvent.click(door);
    expect(where()).toBe("/memory?view=aside");
    expect(screen.getByTestId("memory-set-aside")).toBeTruthy();
  });
});

describe("Memory route: the windows behind the row menu", () => {
  it("Importance is saved, shown again in the window, and taken back when it was not saved", async () => {
    answer();
    renderMemory([FLAT]);
    const set = (value: string) => {
      choose("Deploy pipeline", "importance");
      fireEvent.change(screen.getByTestId("memory-importance-input"), { target: { value } });
      fireEvent.click(screen.getByRole("button", { name: "Save", hidden: true }));
    };
    const shown = () => {
      choose("Deploy pipeline", "importance");
      const value = screen.getByTestId("memory-importance-dialog").querySelector("output")?.textContent;
      fireEvent.click(screen.getByRole("button", { name: "Cancel", hidden: true }));
      return value;
    };
    set("0.75");
    expect(patchMemorySalience).toHaveBeenLastCalledWith("mem", HIT.id, 0.75);
    expect(shown()).toBe("0.75");
    vi.mocked(patchMemorySalience).mockRejectedValueOnce(new Error("disk full"));
    set("0.1");
    await waitFor(() => expect(shown()).toBe("0.75"));
  });

  it("Who gets it: every project, or the ones that are ticked", async () => {
    vi.mocked(fetchKbs).mockResolvedValue([
      { name: "notes", kind: "documents", memory_scope: null },
      { name: "papers", kind: "documents", memory_scope: null },
      { name: "mem", kind: "memory", memory_scope: "global" },
    ] as never);
    const refresh = vi.fn();
    answer({ refresh });
    renderMemory([FLAT]);
    choose("Deploy pipeline", "links");
    await waitFor(() => expect((screen.getByLabelText("Every project") as HTMLInputElement).checked).toBe(true));
    // It is not given to everybody at every turn, and the window says so.
    expect(await screen.findByText(/when its tags fit their project or the question/)).toBeTruthy();
    fireEvent.click(screen.getByLabelText("Only these projects"));
    expect(screen.queryByText(/when its tags fit/)).toBeNull();
    // Nobody is no choice: that is what Forget is for.
    expect((screen.getByRole("button", { name: "Save", hidden: true }) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(await screen.findByLabelText("papers"));
    expect(screen.queryByLabelText("mem")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Save", hidden: true }));
    await waitFor(() => expect(refresh).toHaveBeenCalled());
    expect(setMemoryLinks).toHaveBeenCalledWith("mem", HIT.id, { global: false, linked_kbs: ["papers"] });
    expect(screen.queryByTestId("memory-links-dialog")).toBeNull();
    vi.mocked(fetchKbs).mockResolvedValue([]);
  });
});

describe("Memory route: who gets a memory of one session", () => {
  afterEach(() => void vi.mocked(fetchKbs).mockResolvedValue([]));

  it("is read from the daemon, because that row does not know it; a corpus that is gone is left out", async () => {
    vi.mocked(fetchKbs).mockResolvedValue([
      { name: "notes", kind: "documents", memory_scope: null },
      { name: "papers", kind: "documents", memory_scope: null },
    ] as never);
    vi.mocked(fetchMemoryLinks).mockResolvedValueOnce({ global: false, linked_kbs: ["notes", "removed"] });
    answer({ hits: [{ ...HIT, global: false }] });
    renderMemory(["/memory?session=abc"]);
    choose("Deploy pipeline", "links");
    const save = () => screen.getByRole("button", { name: "Save", hidden: true }) as HTMLButtonElement;
    expect(save().disabled).toBe(true);
    await waitFor(() => expect((screen.getByLabelText("notes") as HTMLInputElement).checked).toBe(true));
    expect((screen.getByLabelText("Only these projects") as HTMLInputElement).checked).toBe(true);
    fireEvent.click(screen.getByLabelText("papers"));
    fireEvent.click(save());
    await waitFor(() =>
      expect(setMemoryLinks).toHaveBeenCalledWith("mem", HIT.id, { global: false, linked_kbs: ["notes", "papers"] }),
    );
  });

  it("cannot be saved when it could not be read", async () => {
    vi.mocked(fetchMemoryLinks).mockRejectedValueOnce(new Error("offline"));
    answer();
    renderMemory([FLAT]);
    choose("Deploy pipeline", "links");
    expect((await screen.findByRole("alert")).textContent).toContain("offline");
    expect((screen.getByRole("button", { name: "Save", hidden: true }) as HTMLButtonElement).disabled).toBe(true);
  });
});

describe("Memory route: order, search and lenses", () => {
  const COLD = { ...HIT, id: "cold", title: "Cold", recall_count: 1, read_pct: 80 };
  const HOT = { ...HIT, id: "hot", title: "Hot", recall_count: 3 };
  const names = () => screen.getAllByTestId("memory-item").map((e) => e.dataset.id);
  const askedSort = () => vi.mocked(useMemories).mock.lastCall?.[4];

  it("newest first is the bare address; another order is asked of the daemon and kept in the address", () => {
    answer({ hits: [COLD, HOT] });
    renderMemory();
    expect(askedSort()).toBe("newest");
    fireEvent.click(screen.getByTestId("memory-menu"));
    expect(screen.getByTestId("memory-sort-newest").getAttribute("aria-checked")).toBe("true");
    fireEvent.click(screen.getByTestId("memory-sort-unverified"));
    expect(where()).toBe("/memory?sort=unverified");
    expect(askedSort()).toBe("unverified");
    fireEvent.click(screen.getByTestId("memory-menu"));
    fireEvent.click(screen.getByTestId("memory-sort-newest"));
    expect(where()).toBe("/memory");
  });

  it("a search keeps its own order, best match first, until another one is asked for", async () => {
    answer({ hits: [COLD, HOT], total: null });
    renderMemory(["/memory?q=x"]);
    // The question above the field is awaited too.
    await screen.findAllByTestId("memory-item");
    expect(names()).toEqual(["cold", "hot"]);
    fireEvent.click(screen.getByTestId("memory-menu"));
    expect(screen.getByTestId("memory-sort-newest").getAttribute("aria-checked")).toBe("false");
    fireEvent.click(screen.getByTestId("memory-sort-unverified"));
    expect(names()).toEqual(["hot", "cold"]);
    expect(where()).toBe("/memory?q=x&sort=unverified");
  });

  it("the search goes to the address 250 ms after the last key, and is read back from it", () => {
    vi.useFakeTimers();
    answer();
    renderMemory([`${FLAT}&sort=unverified`]);
    const input = screen.getByLabelText("Search memories") as HTMLInputElement;
    fireEvent.change(input, { target: { value: "ta" } });
    fireEvent.change(input, { target: { value: "tabs" } });
    act(() => void vi.advanceTimersByTime(249));
    expect(where()).toBe("/memory?kb=notes&sort=unverified");
    act(() => void vi.advanceTimersByTime(1));
    expect(where()).toBe("/memory?kb=notes&sort=unverified&q=tabs");
    cleanup();

    renderMemory(["/memory?q=tabs&scope=global"]);
    expect((screen.getByLabelText("Search memories") as HTMLInputElement).value).toBe("tabs");
    expect(vi.mocked(useMemories).mock.lastCall?.slice(0, 2)).toEqual(["global", "tabs"]);
  });

  it("the links of other pages say what they show, and one button shows all again", async () => {
    vi.mocked(fetchKbs).mockResolvedValue([
      { name: "memory-alpha", kind: "memory", memory_scope: "project" },
      { name: "notes", kind: "documents", memory_scope: null },
    ] as never);
    const args = () => {
      const [scope, , session, forKb, , project] = vi.mocked(useMemories).mock.lastCall!;
      return [scope, session, forKb, project];
    };
    const cases = [
      ["/memory?session=abc", "memory-session-lens", "Only memories from session abc", ["all", "abc", null, null]],
      ["/memory?kb=notes", "memory-kb-lens", "Only memories for notes", ["all", null, "notes", null]],
      ["/memory?scope=project&project=memory-alpha", "memory-scope-lens", "Only memories kept for alpha", ["project", null, null, "memory-alpha"]],
      ["/memory?scope=global", "memory-scope-lens", "Only memories from the shared corpora", ["global", null, null, null]],
    ] as const;
    for (const [at, lens, words, asked] of cases) {
      answer();
      renderMemory([at]);
      expect(screen.getByTestId(lens).textContent).toContain(words);
      expect(args()).toEqual(asked);
      fireEvent.click(within(screen.getByTestId(lens)).getByRole("button", { name: "Show all" }));
      expect(where()).toBe("/memory");
      cleanup();
    }
    // A name that is no project's memory corpus counts as every project.
    answer();
    renderMemory(["/memory?scope=project&project=notes"]);
    await waitFor(() => expect(args()).toEqual(["project", null, null, null]));
    vi.mocked(fetchKbs).mockResolvedValue([]);
  });

  it("nothing found offers the way back to all of them", () => {
    answer({ hits: [], total: null });
    renderMemory(["/memory?q=zzz&scope=project"]);
    expect(screen.getByTestId("memory-empty").textContent).toContain("No memory matches");
    fireEvent.click(within(screen.getByTestId("memory-empty")).getByRole("button", { name: "Show all" }));
    expect(where()).toBe("/memory");
  });
});

describe("Memory route: what it says about the list", () => {
  it("while a new search is answered the old rows stay, and the count says so", () => {
    answer({ refreshing: true });
    renderMemory(["/memory?q=pipe&scope=global"]);
    expect(screen.getAllByTestId("memory-item")).toHaveLength(1);
    expect(screen.getByTestId("memory-count").textContent).toBe("Searching\u2026");
  });

  it("a full search says it holds only the best", () => {
    answer({ hits: many(RECALL_CAP), total: null });
    renderMemory(["/memory?q=x&scope=global"]);
    expect(screen.getByTestId("memory-rest").textContent).toContain("50 best matches");
  });

  it("names a corpus that did not answer, and one that is paused", async () => {
    vi.mocked(fetchKbs).mockResolvedValue([
      { name: "mem", kind: "memory", memory_scope: "global", paused: true },
      { name: "notes", kind: "documents", memory_scope: null, paused: true },
    ] as never);
    const refresh = vi.fn();
    answer({ missing: ["memory-beta"], refresh });
    renderMemory([FLAT]);
    const missing = screen.getByTestId("memory-missing");
    expect(missing.textContent).toContain("memory-beta did not answer");
    fireEvent.click(within(missing).getByRole("button"));
    expect(refresh).toHaveBeenCalledTimes(1);
    expect((await screen.findByTestId("memory-paused")).textContent).toContain("mem is paused");
    expect(screen.getByTestId("memory-paused").textContent).not.toContain("notes");
    vi.mocked(fetchKbs).mockResolvedValue([]);
  });

  it("a failed load can be tried again", () => {
    const refresh = vi.fn();
    answer({ hits: [], error: "daemon unreachable", refresh });
    renderMemory([FLAT]);
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(refresh).toHaveBeenCalledTimes(1);
  });
});

describe("Memory route: by project", () => {
  const GROUPS = {
    groups: [
      { name: "*", total: 1209, hits: [HIT, { ...HIT, id: "e2", title: "For all" }] },
      { name: "alpha", total: 2, hits: [{ ...HIT, id: "a1", title: "Shared fact", global: false, linked_kbs: ["alpha", "beta"] }] },
      { name: "beta", total: 1, hits: [{ ...HIT, id: "a1", title: "Shared fact", global: false, linked_kbs: ["alpha", "beta"] }] },
    ],
    total: 1211,
    ms: 1,
  };
  const chips = () => within(screen.getByTestId("memory-chips"));
  // `clearAllMocks` keeps what a mock answers.
  afterEach(() => {
    vi.mocked(fetchMemoryGroups).mockResolvedValue({ groups: [{ name: "*", total: 1, hits: [HIT] }], total: 1, ms: 1 });
  });

  it("every project comes first, and each group leads to all of its memories", async () => {
    vi.mocked(fetchMemoryGroups).mockResolvedValue(GROUPS);
    answer();
    renderMemory(["/memory?sort=strongest"]);
    const groups = await screen.findAllByTestId("memory-group");
    expect(fetchMemoryGroups).toHaveBeenCalledWith("strongest", expect.anything());
    expect(groups.map((g) => within(g).getByRole("heading").textContent)).toEqual(["Every project", "alpha", "beta"]);
    expect(screen.getByTestId("memory-count").textContent).toBe("1,211 memories");
    // A memory of two projects stands in both and names the other one.
    expect(within(groups[1]).getByTestId("memory-meta").textContent).toContain("also in beta");
    expect(within(groups[2]).getByTestId("memory-meta").textContent).toContain("also in alpha");
    expect(within(groups[2]).queryByRole("link", { name: /Show all/ })).toBeNull();
    // The list itself is not asked for: it would load a page nobody sees.
    expect(vi.mocked(useMemories).mock.lastCall?.slice(6)).toEqual([null, false]);

    const all = within(groups[0]).getByRole("link", { name: /Show all/ });
    expect(all.textContent).toBe("Show all 1,209");
    fireEvent.click(all);
    expect(where()).toBe("/memory?sort=strongest&group=*");
    expect(vi.mocked(useMemories).mock.lastCall?.slice(6)).toEqual(["*", true]);
    expect(chips().getByRole("link", { name: "Every project" }).getAttribute("aria-current")).toBe("page");
    fireEvent.click(chips().getByRole("link", { name: "All" }));
    expect(where()).toBe("/memory?sort=strongest");
  });

  it("more than six projects are behind one chip, and the shown one is never hidden", async () => {
    const names = ["*", "a", "b", "c", "d", "e", "f", "g"];
    vi.mocked(fetchMemoryGroups).mockResolvedValue({
      groups: names.map((name) => ({ name, total: 1, hits: [HIT] })),
      total: 1,
      ms: 1,
    });
    answer();
    renderMemory(["/memory?group=g"]);
    await screen.findByTestId("memory-chips");
    expect(chips().getAllByRole("link").map((l) => l.textContent)).toEqual(["All", "Every project", "a", "b", "c", "d", "g"]);
    fireEvent.click(screen.getByTestId("memory-chips-more"));
    fireEvent.click(screen.getByRole("menuitem", { name: "f" }));
    expect(where()).toBe("/memory?group=f");
  });

  it("a search leaves the project and looks through all", async () => {
    vi.useFakeTimers();
    vi.mocked(fetchMemoryGroups).mockResolvedValue(GROUPS);
    answer();
    renderMemory(["/memory?group=alpha"]);
    fireEvent.change(screen.getByLabelText("Search memories"), { target: { value: "tabs" } });
    act(() => void vi.advanceTimersByTime(250));
    expect(where()).toBe("/memory?q=tabs");
    expect(vi.mocked(useMemories).mock.lastCall?.slice(6)).toEqual([null, true]);
    expect(screen.queryByTestId("memory-chips")).toBeNull();
  });

  it("the arrows go from one group into the next, and the page is one tab stop", async () => {
    vi.mocked(fetchMemoryGroups).mockResolvedValue(GROUPS);
    answer();
    renderMemory();
    await screen.findAllByTestId("memory-group");
    const titles = screen.getAllByTestId("memory-item").map((r) => within(r).getByRole("link"));
    expect(titles.map((l) => l.tabIndex)).toEqual([0, -1, -1, -1]);
    titles[1].focus();
    fireEvent.keyDown(titles[1], { key: "ArrowDown" });
    expect(document.activeElement).toBe(titles[2]);
    expect(titles.map((l) => l.tabIndex)).toEqual([-1, -1, 0, -1]);
  });

  it("says when there are none, and when they did not come", async () => {
    vi.mocked(fetchMemoryGroups).mockResolvedValue({ groups: [], total: 0, ms: 1 });
    answer();
    renderMemory();
    expect((await screen.findByTestId("memory-empty")).textContent).toContain("No memories yet");
    cleanup();
    vi.mocked(fetchMemoryGroups).mockRejectedValueOnce(new Error("daemon unreachable"));
    renderMemory();
    expect(await screen.findByText(/daemon unreachable/)).toBeTruthy();
  });
});

describe("Memory route: the question on top", () => {
  const asked = (over = {}) => ({
    items: [
      {
        kb: "mem",
        id: "f1",
        title: "Wrong port",
        reason_kind: "flagged",
        reason: "flagged",
        urgency: 2,
        flag_reason: "the port moved",
        flag_comment_id: "c1",
        ...over,
      },
    ],
    total: 1,
    scanned: 9,
    high_salience_threshold: 0.7,
    dormant_days: 60,
  });

  it("stands on the page itself and not over a list another page asked for", async () => {
    vi.mocked(fetchMemoryTriage).mockResolvedValueOnce(asked());
    answer();
    renderMemory();
    expect((await screen.findByTestId("memory-check")).textContent).toContain("the port moved");
    cleanup();
    vi.mocked(fetchMemoryTriage).mockClear();
    renderMemory([FLAT]);
    await act(async () => {});
    expect(fetchMemoryTriage).not.toHaveBeenCalled();
    expect(screen.queryByTestId("memory-check")).toBeNull();
  });

  it("new memories that wait for a yes are one line with the way to the Inbox, and none when there are none", async () => {
    vi.mocked(fetchProposals).mockResolvedValueOnce({ items: [], total: 2 });
    let come = (_: ReturnType<typeof asked>) => {};
    vi.mocked(fetchMemoryTriage).mockImplementationOnce(() => new Promise((ok) => (come = ok)));
    answer();
    renderMemory();
    await act(async () => {});
    await act(async () => come(asked()));
    const line = await screen.findByTestId("memory-check-new");
    expect(line.textContent).toContain("2 new memories wait for your yes.");
    expect(within(line).getByRole("link", { name: "Show" }).getAttribute("href")).toBe("/inbox");
    cleanup();
    answer();
    renderMemory();
    expect(await screen.findByText("Deploy pipeline")).toBeTruthy();
    expect(screen.queryByTestId("memory-check-new")).toBeNull();
  });

  it("new memories are counted also when that answer is slower than the question", async () => {
    let come = (_: { items: never[]; total: number }) => {};
    vi.mocked(fetchProposals).mockImplementationOnce(() => new Promise((ok) => (come = ok)));
    vi.mocked(fetchMemoryTriage).mockResolvedValueOnce(asked());
    answer();
    renderMemory();
    await act(async () => {});
    expect(screen.queryByTestId("memory-count")).toBeNull();
    await act(async () => come({ items: [], total: 1 }));
    expect((await screen.findByTestId("memory-check-new")).textContent).toContain("1 new memory waits for your yes.");
  });

  it("new memories that are counted late get the line that was kept for them", async () => {
    vi.useFakeTimers();
    try {
      let come = (_: { items: never[]; total: number }) => {};
      vi.mocked(fetchProposals).mockImplementationOnce(() => new Promise((ok) => (come = ok)));
      answer();
      renderMemory();
      await act(async () => void (await vi.advanceTimersByTimeAsync(1600)));
      expect(screen.getByTestId("memory-check-new").textContent).toContain("Looking for new memories");
      await act(async () => {
        come({ items: [], total: 2 });
        await vi.advanceTimersByTimeAsync(10);
      });
      expect(screen.getByTestId("memory-check-new").textContent).toContain("2 new memories wait for your yes.");
    } finally {
      vi.useRealTimers();
    }
  });

  it("waits together with the list, so nothing moves when it comes", async () => {
    let come = (_: ReturnType<typeof asked>) => {};
    vi.mocked(fetchMemoryTriage).mockImplementationOnce(() => new Promise((ok) => (come = ok)));
    answer();
    renderMemory();
    expect(screen.queryByTestId("memory-count")).toBeNull();
    await act(async () => come(asked()));
    await waitFor(() => expect(screen.getByTestId("memory-check")).toBeTruthy());
    expect(await screen.findByText("Deploy pipeline")).toBeTruthy();
  });

  it("that comes late is one line until the reader opens it", async () => {
    vi.useFakeTimers();
    let come = (_: ReturnType<typeof asked>) => {};
    vi.mocked(fetchMemoryTriage).mockImplementationOnce(() => new Promise((ok) => (come = ok)));
    answer();
    renderMemory();
    await act(async () => void (await vi.advanceTimersByTimeAsync(1500)));
    expect(screen.getByText("Deploy pipeline")).toBeTruthy();
    expect(screen.getByTestId("memory-check-late").textContent).toContain("Looking for memories");
    await act(async () => {
      come(asked());
      await vi.advanceTimersByTimeAsync(10);
    });
    expect(screen.queryByTestId("memory-check")).toBeNull();
    expect(screen.getByTestId("memory-check-late").textContent).toContain("To check: 1.");
    fireEvent.click(screen.getByRole("button", { name: "Show" }));
    expect(screen.getByTestId("memory-check").textContent).toContain("the port moved");
  });

  it("that fails leaves the list standing", async () => {
    vi.mocked(fetchMemoryTriage).mockRejectedValueOnce(new Error("boom"));
    answer();
    renderMemory();
    expect(await screen.findByTestId("memory-check-error")).toBeTruthy();
    expect(await screen.findByText("Deploy pipeline")).toBeTruthy();
  });
});

describe("Memory route: how memory works", () => {
  it("is behind the page menu, with the way back", async () => {
    answer();
    renderMemory();
    fireEvent.click(screen.getByTestId("memory-menu"));
    fireEvent.click(screen.getByTestId("memory-how-door"));
    expect(where()).toBe("/memory?view=how");
    expect(screen.getByTestId("agent-eye-simulator")).toBeTruthy();
    await waitFor(() => expect((screen.getByLabelText(/^Balanced/) as HTMLInputElement).checked).toBe(true));
    fireEvent.click(screen.getByRole("link", { name: "Memory" }));
    expect(where()).toBe("/memory");
  });

  it("the policy flips at once, and flips back with a reason when it was not saved", async () => {
    answer();
    renderMemory(["/memory?view=how"]);
    const strict = () => (screen.getByLabelText(/^Strict/) as HTMLInputElement).checked;
    await waitFor(() => expect((screen.getByLabelText(/^Balanced/) as HTMLInputElement).checked).toBe(true));
    vi.mocked(setMemoryPolicy).mockRejectedValueOnce(new Error("read-only"));
    fireEvent.click(screen.getByLabelText(/^Strict/));
    expect(setMemoryPolicy).toHaveBeenCalledWith("strict");
    expect((await screen.findByRole("alert")).textContent).toContain("read-only");
    expect(strict()).toBe(false);
    vi.mocked(setMemoryPolicy).mockResolvedValueOnce({ policy: "strict", drop_threshold: 0.2 });
    fireEvent.click(screen.getByLabelText(/^Strict/));
    await waitFor(() => expect(strict()).toBe(true));
  });
});

describe("Memory route: keyboard", () => {
  it("the list is one tab stop and the arrows move between the memories", () => {
    answer({ hits: many(3) });
    renderMemory([FLAT]);
    const links = many(3).map((h) => screen.getByRole("link", { name: h.title }));
    expect(links.map((l) => l.tabIndex)).toEqual([0, -1, -1]);
    links[0].focus();
    fireEvent.keyDown(links[0], { key: "ArrowDown" });
    expect(document.activeElement).toBe(links[1]);
    expect(links.map((l) => l.tabIndex)).toEqual([-1, 0, -1]);
    fireEvent.keyDown(links[1], { key: "End" });
    expect(document.activeElement).toBe(links[2]);
  });
});

describe("Memory route: on a phone", () => {
  beforeEach(() => void (phone.on = true));

  it("the row menu is a sheet, with importance in steps", async () => {
    answer({ hits: [{ ...HIT, session_id: "s1" }] });
    renderMemory([FLAT]);
    fireEvent.click(screen.getByTestId("memory-more"));
    const sheet = screen.getByRole("dialog", { name: "memory actions" });
    const lines = ["pin", "details", "links", "importance", "copy", "forget"];
    for (const id of lines) expect(within(sheet).getByTestId(`memory-act-${id}`)).toBeTruthy();
    const session = within(sheet).getByRole("link", { name: /Session that wrote it/ });
    expect(session.getAttribute("href")).toBe("/sessions/s1");
    fireEvent.click(within(sheet).getByRole("button", { name: "more important" }));
    expect(patchMemorySalience).toHaveBeenCalledWith("mem", HIT.id, 0.47);
    fireEvent.click(within(sheet).getByTestId("memory-act-details"));
    expect(await screen.findByTestId("provenance-thread")).toBeTruthy();
  });

  it("the search opens from an icon and closes empty", () => {
    answer();
    renderMemory([FLAT]);
    expect(screen.queryByLabelText("Search memories")).toBeNull();
    fireEvent.click(screen.getByTestId("memory-search-toggle"));
    const input = screen.getByLabelText("Search memories") as HTMLInputElement;
    expect(document.activeElement).toBe(input);
    fireEvent.change(input, { target: { value: "tabs" } });
    fireEvent.click(screen.getByTestId("memory-search-toggle"));
    expect(screen.queryByLabelText("Search memories")).toBeNull();
  });
});
