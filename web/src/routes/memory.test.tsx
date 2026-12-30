// @vitest-environment jsdom
//
// MI-W3.R — the SalienceEdit control (click-to-edit number input → PATCH
// …/memories/{id}/salience) had zero automated coverage: neither the
// click-to-edit UI nor the optimistic-overlay-with-rollback wiring around
// it (`updateSalience`, this file's `Memory` component) was exercised.
// Renders the REAL `Memory` route (not a re-implemented harness) with
// `useMemories` + the API client mocked, so the actual rollback code path
// is what's under test — the rollback is the risky half: a rejected PATCH
// must not leave the optimistic value stuck.
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, useLocation } from "react-router-dom";
import Memory from "./memory";
import ConfirmProvider from "../components/ConfirmProvider";
import { useMemories, type UseMemories } from "../hooks/useMemories";
import { RECALL_CAP } from "../lib/memoryCount";
import type { MemorySort } from "../lib/memorySort";
import { installMemStorage } from "../lib/memStorage.testutil";
import {
  fetchKbs,
  fetchMemoryLineage,
  fetchMemoryTriage,
  forgetMemory,
  pinMemory,
  patchMemorySalience,
  setMemoryPolicy,
  type MemoryLineageResponse,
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
    // Mocked so `DecayRail`/`MemoryRow`'s shared `useMemoryPolicy` fetch
    // resolves quietly instead of hitting a real daemon — unrelated to the
    // control under test.
    fetchMemoryPolicy: vi.fn(async () => ({ policy: "balanced" as const, drop_threshold: 0.15 })),
    setMemoryPolicy: vi.fn(),
    // MI-W4.4 — `HygieneQueue` renders unconditionally on /memory now;
    // mocked quiet-empty so it never surfaces an unrelated `role="alert"`
    // in tests asserting "no alert" for a DIFFERENT control. FIX2 —
    // `high_salience_threshold`/`dormant_days` are now REQUIRED wire
    // fields (also gates whether the quadrant scatter renders at all).
    fetchMemoryTriage: vi.fn(async () => ({
      items: [],
      scanned: 0,
      high_salience_threshold: 0.7,
      dormant_days: 60,
    })),
    // MI-W4.3 — the lineage viewer's fetch; mocked per-test where needed.
    fetchMemoryLineage: vi.fn(),
    // CT-E4 — the provenance dossier now opens from this route's rows even
    // without an origin session, so its own data lanes need quiet defaults:
    // the CT-B2 recall-history fetch and the CT-B6 coderef-hints fetch.
    fetchMemoryRecalledBy: vi.fn(async () => ({ rows: [] })),
    fetchCodeRefs: vi.fn(async () => ({ ref_count: 0, never_scanned: true, refs: [] })),
  };
});

// The route keeps its place in the list and the statistics column in browser storage.
beforeEach(() => void installMemStorage());

// jsdom lays nothing out, and only the rows near the window are drawn: the list's column is 800 px tall, a row 120.
beforeAll(() => {
  Object.defineProperty(Element.prototype, "clientHeight", { configurable: true, get: () => 800 });
  Object.defineProperty(HTMLElement.prototype, "offsetHeight", {
    configurable: true,
    get(this: HTMLElement) {
      return this.dataset.index === undefined ? 0 : 120;
    },
  });
  vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
});

// jsdom's <dialog> doesn't implement showModal() in every version this repo
// might run under (the lineage viewer opens a native <dialog>).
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

/// Click the salience button into edit mode, replace the draft value, and
/// blur (the control commits on blur/Enter — see `SalienceEdit`).
function editSalience(next: string) {
  fireEvent.click(screen.getByTestId("memory-salience-value"));
  const input = screen.getByTestId("memory-salience-input") as HTMLInputElement;
  fireEvent.change(input, { target: { value: next } });
  fireEvent.blur(input);
}

describe("Memory route — SalienceEdit control + optimistic rollback", () => {
  beforeEach(() => {
    answer({
      hits: [HIT],
    });
  });

  afterEach(() => {
    cleanup();
    vi.clearAllMocks();
  });

  it("Enter saves and is over: the number that takes the focus is not pressed by the same key", async () => {
    vi.mocked(patchMemorySalience).mockResolvedValueOnce({ id: HIT.id, salience: 0.75 });
    renderMemory();
    fireEvent.click(screen.getByTestId("memory-salience-value"));
    const input = screen.getByTestId("memory-salience-input");
    fireEvent.change(input, { target: { value: "0.75" } });
    expect(fireEvent.keyDown(input, { key: "Enter" }), "the key's own action is prevented").toBe(false);
    await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId("memory-salience-value")));
    expect(patchMemorySalience).toHaveBeenCalledWith("mem", "abc123abc123", 0.75);
  });

  it("renders the control, edits the value, and PATCHes the client wrapper with (kb, id, value)", async () => {
    vi.mocked(patchMemorySalience).mockResolvedValueOnce({
      id: HIT.id,
      salience: 0.75,
    });

    renderMemory();
    expect(screen.getByTestId("memory-salience-value").textContent).toBe("0.42");

    editSalience("0.75");

    await waitFor(() => {
      expect(patchMemorySalience).toHaveBeenCalledWith("mem", "abc123abc123", 0.75);
    });
    // Optimistic value sticks once the PATCH resolves.
    await waitFor(() => {
      expect(screen.getByTestId("memory-salience-value").textContent).toBe("0.75");
    });
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("rolls back the optimistic value when the PATCH rejects", async () => {
    vi.mocked(patchMemorySalience).mockRejectedValueOnce(new Error("network down"));

    renderMemory();
    editSalience("0.99");

    await waitFor(() => {
      expect(patchMemorySalience).toHaveBeenCalledWith("mem", "abc123abc123", 0.99);
    });
    // The risky path: a rejected PATCH must roll the row back to the
    // pre-edit value, not leave the optimistic (never-persisted) one shown.
    await waitFor(() => {
      expect(screen.getByTestId("memory-salience-value").textContent).toBe("0.42");
    });
    expect(screen.getByRole("alert").textContent).toContain("network down");
  });
});

describe("Memory route — MI-W4.1 decay-policy control (hoisted to useMemoryPolicy)", () => {
  beforeEach(() => {
    answer({
      hits: [HIT],
    });
  });

  afterEach(() => {
    cleanup();
    vi.clearAllMocks();
  });

  it("flips the policy optimistically and keeps it once the PUT resolves", async () => {
    vi.mocked(setMemoryPolicy).mockResolvedValueOnce({
      policy: "strict",
      drop_threshold: 0.2,
    });
    renderMemory();
    await waitFor(() => {
      expect(screen.getByRole("button", { name: "balanced" }).getAttribute("aria-pressed")).toBe(
        "true",
      );
    });

    fireEvent.click(screen.getByRole("button", { name: "strict" }));

    await waitFor(() => {
      expect(setMemoryPolicy).toHaveBeenCalledWith("strict");
    });
    await waitFor(() => {
      expect(screen.getByRole("button", { name: "strict" }).getAttribute("aria-pressed")).toBe(
        "true",
      );
    });
  });

  it("rolls back the optimistic policy flip when the PUT rejects", async () => {
    vi.mocked(setMemoryPolicy).mockRejectedValueOnce(new Error("daemon unreachable"));
    renderMemory();
    await waitFor(() => {
      expect(screen.getByRole("button", { name: "balanced" }).getAttribute("aria-pressed")).toBe(
        "true",
      );
    });

    fireEvent.click(screen.getByRole("button", { name: "loose" }));

    await waitFor(() => {
      expect(screen.getByRole("alert").textContent).toContain("daemon unreachable");
    });
    // Rolled back to the pre-flip policy, not left on the failed "loose".
    expect(screen.getByRole("button", { name: "balanced" }).getAttribute("aria-pressed")).toBe(
      "true",
    );
    expect(screen.getByRole("button", { name: "loose" }).getAttribute("aria-pressed")).toBe(
      "false",
    );
  });
});

describe("Memory route — MI-W4.1/W4.3 row health column + lineage action", () => {
  beforeEach(() => {
    answer({
      hits: [{ ...HIT, salience: 0.9, age_days: 0, decay_k: 0.01 }],
    });
  });

  afterEach(() => {
    cleanup();
    vi.clearAllMocks();
  });

  it("renders a decay sparkline in the health column for a recalled memory", () => {
    answer({
      hits: [{ ...HIT, salience: 0.9, age_days: 0, decay_k: 0.01, recall_count: 2 }],
    });
    renderMemory();
    expect(screen.getByTestId("decay-sparkline")).toBeTruthy();
  });

  it("renders no sparkline for a memory that has never been recalled", () => {
    renderMemory();
    expect(screen.queryByTestId("decay-sparkline")).toBeNull();
  });

  it("states the half-life once in the header, never on a row", () => {
    answer({
      hits: [{ ...HIT, salience: 0.9, age_days: 0, decay_k: 0.01, recall_count: 2 }],
    });
    renderMemory();
    expect(screen.getByTestId("memory-halflife").textContent).toContain("score halves every ~69d");
    expect(screen.queryByTestId("decay-sparkline-label")).toBeNull();
    const row = screen.getByTestId("memory-item");
    expect(row.textContent).not.toContain("score halves every");
  });

  it("the more-actions button toggles the strip open state", () => {
    renderMemory();
    const more = screen.getByRole("button", { name: "more actions" });
    expect(more.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(more);
    expect(more.getAttribute("aria-expanded")).toBe("true");
  });

  it("opens the lineage viewer when the lineage action is clicked", async () => {
    vi.mocked(fetchMemoryLineage).mockResolvedValueOnce({
      id: HIT.id,
      start: {
        id: HIT.id,
        title: HIT.title,
        created_unix: 1_700_000_000,
        forgotten: false,
        pinned: false,
      },
      supersedes_chain: [],
      superseded_by_chain: [],
    } as MemoryLineageResponse);

    renderMemory();
    expect(screen.queryByTestId("lineage-viewer")).toBeNull();

    fireEvent.click(screen.getByTitle("view supersede lineage"));

    await waitFor(() => {
      expect(screen.getByTestId("lineage-viewer")).toBeTruthy();
    });
    await waitFor(() => {
      expect(fetchMemoryLineage).toHaveBeenCalledWith("mem", "abc123abc123", expect.anything());
    });
  });
});

const PROVENANCE_TITLE =
  "open this memory's provenance dossier — origin, currency, attention, and the session chain when one exists";

describe("Memory route — MI-W4.6 → CT-E4 provenance action (widened gate)", () => {
  afterEach(() => {
    cleanup();
    vi.clearAllMocks();
  });

  it("CT-E4 — the dossier opens for a memory with NO origin session: hand-written origin + honest chain absence", async () => {
    answer({
      hits: [HIT], // HIT carries no session_id
    });
    renderMemory();
    const btn = screen.getByTitle(PROVENANCE_TITLE) as HTMLButtonElement;
    expect(btn.disabled).toBe(false);

    fireEvent.click(btn);

    await waitFor(() => {
      expect(screen.getByTestId("provenance-thread")).toBeTruthy();
    });
    expect(screen.getByTestId("provenance-origin").textContent).toContain("hand-written");
    // The why-chain renders its honest absence — never the misleading
    // "capture no longer indexed" line, and never a session hop.
    expect(screen.getByTestId("provenance-no-origin-session")).toBeTruthy();
    expect(screen.queryByTestId("provenance-no-session")).toBeNull();
    expect(screen.queryByTestId("provenance-session")).toBeNull();
  });

  it("the dossier still opens for a memory WITH an origin session", async () => {
    answer({
      hits: [{ ...HIT, session_id: "sid-abc" }],
    });
    renderMemory();
    const btn = screen.getByTitle(PROVENANCE_TITLE) as HTMLButtonElement;
    expect(btn.disabled).toBe(false);

    fireEvent.click(btn);

    await waitFor(() => {
      expect(screen.getByTestId("provenance-thread")).toBeTruthy();
    });
    expect(screen.getByTestId("provenance-origin").textContent).toContain("session-born");
  });
});

describe("Memory route — CT-E4 tension badge + ?sort=unverified", () => {
  afterEach(() => {
    cleanup();
    vi.clearAllMocks();
  });

  // Three rows in recall-score order: A never recalled, B agent-hot-human-
  // cold (5 recalls, never opened), C recalled twice but READ.
  const A = { ...HIT, id: "aaaaaaaaaaaa", title: "A Fact", recall_count: 0 };
  const B = { ...HIT, id: "bbbbbbbbbbbb", title: "B Fact", recall_count: 5 };
  const C = { ...HIT, id: "cccccccccccc", title: "C Fact", recall_count: 2, read_pct: 90 };

  function mockRows(hits = [A, B, C]) {
    answer({
      hits,
    });
  }

  function rowIds(): (string | null)[] {
    return screen.getAllByTestId("memory-item").map((el) => el.getAttribute("data-id"));
  }

  it("the badge renders the exact CT-B6 wording on an agent-hot-human-cold row only", () => {
    mockRows();
    renderMemory();
    const badges = screen.getAllByTestId("memory-tension");
    expect(badges).toHaveLength(1); // B only — A never recalled, C was read
    expect(badges[0].textContent).toBe("Recalled 5× by agents · never opened by you");
  });

  function pick(sort: MemorySort) {
    fireEvent.click(screen.getByTestId("memory-sort"));
    fireEvent.click(screen.getByTestId(`memory-sort-${sort}`));
  }

  it("no badge once the human has opened it, or when never recalled", () => {
    mockRows([A, C]);
    renderMemory();
    expect(screen.queryByTestId("memory-tension")).toBeNull();
  });

  it("the list is ordered by the daemon: the page asks for the order and leaves the rows as they come", () => {
    mockRows();
    renderMemory(["/memory?sort=unverified"]);
    expect(vi.mocked(useMemories).mock.lastCall?.[4]).toBe("unverified");
    expect(rowIds()).toEqual([A.id, B.id, C.id]);
  });

  it("a search comes whole, so its rows are ordered here: the bucket first, then recall_count DESC", () => {
    mockRows();
    renderMemory(["/memory?q=fact&sort=unverified"]);
    // B (hot) → C (cold, 2 recalls) → A (cold, never recalled).
    expect(rowIds()).toEqual([B.id, C.id, A.id]);
  });

  it("the order is picked from a menu and kept in the address; strongest is the bare one", () => {
    mockRows();
    renderMemory();
    expect(vi.mocked(useMemories).mock.lastCall?.[4]).toBe("strongest");
    pick("least-recalled");
    expect(screen.getByTestId("where").textContent).toBe("/memory?sort=least-recalled");
    expect(vi.mocked(useMemories).mock.lastCall?.[4]).toBe("least-recalled");
    fireEvent.click(screen.getByTestId("memory-sort"));
    expect(screen.getByTestId("memory-sort-least-recalled").getAttribute("aria-checked")).toBe("true");
    fireEvent.click(screen.getByTestId("memory-sort-strongest"));
    expect(screen.getByTestId("where").textContent).toBe("/memory");
  });
});

describe("Memory route — MI-W4.7 scope overlap", () => {
  afterEach(() => {
    cleanup();
    vi.clearAllMocks();
  });

  it("renders the scope-overlap summary over the currently-loaded hits", () => {
    answer({
      hits: [
        { ...HIT, id: "a", kb: "alpha", global: false, linked_kbs: [] },
        { ...HIT, id: "b", kb: "beta", global: false, linked_kbs: [] },
      ],
    });
    renderMemory();
    const rows = screen.getAllByTestId("scope-overlap-row");
    expect(rows).toHaveLength(2);
  });

  it("failure path: renders the scope-overlap empty state when there are no memories", () => {
    answer({
      hits: [],
    });
    renderMemory();
    expect(screen.getByTestId("scope-overlap-empty")).toBeTruthy();
  });
});

describe("Memory route: how many there are", () => {
  afterEach(() => {
    cleanup();
    vi.clearAllMocks();
  });

  it("each number says whether it is of all corpora, of this list or of the loaded rows", async () => {
    vi.mocked(fetchMemoryTriage).mockResolvedValueOnce({
      items: [],
      scanned: 1209,
      high_salience_threshold: 0.7,
      dormant_days: 60,
    });
    answer({ hits: many(RECALL_CAP), total: 1034, hasMore: true });
    renderMemory();
    expect(screen.getByTestId("memory-count").textContent).toBe("50 of 1,034 memories");
    const rail = screen.getByLabelText("memory stats");
    await waitFor(() => expect(rail.textContent).toContain("in total1,209"));
    expect(rail.textContent).toContain("in this list1,034");
    expect(rail.textContent).toContain("loaded so far50");
    const basis = "From the 50 memories loaded so far, of 1,034.";
    expect(rail.textContent).toContain(basis);
    expect(screen.getByTestId("recall-quadrant").textContent).toContain(basis);
    expect(screen.getByTestId("scope-overlap").textContent).toContain(basis);
  });

  it("a list that is all here has no button for more, and says so under its numbers", () => {
    answer({ hits: many(3) });
    renderMemory();
    expect(screen.getByTestId("memory-count").textContent).toBe("3 memories");
    expect(screen.queryByTestId("memory-more-rows")).toBeNull();
    expect(screen.queryByTestId("memory-rest")).toBeNull();
    expect(screen.getByTestId("scope-overlap").textContent).toContain("From all 3 memories in this list.");
  });

  it("a full search says it holds only the best", () => {
    answer({ hits: many(RECALL_CAP), total: null });
    renderMemory(["/memory?q=tabs"]);
    expect(screen.getByTestId("memory-rest").textContent).toContain("the 50 best matches");
  });

  it("names a corpus that did not answer", () => {
    const refresh = vi.fn();
    answer({ missing: ["facts"], refresh });
    renderMemory();
    const note = screen.getByTestId("memory-missing");
    expect(note.textContent).toContain("facts did not answer");
    fireEvent.click(within(note).getByRole("button", { name: "Try again" }));
    expect(refresh).toHaveBeenCalledTimes(1);
  });
});

describe("Memory route: loading, filtering and coming back", () => {
  afterEach(() => {
    cleanup();
    vi.useRealTimers();
    vi.clearAllMocks();
  });

  it("the tools under the list wait for the first answer, so the rows cannot push them away", () => {
    answer({ hits: [], loading: true });
    renderMemory();
    expect(screen.queryByTestId("hygiene-queue")).toBeNull();
    expect(screen.queryByTestId("scope-overlap")).toBeNull();
    expect(screen.queryByTestId("memory-empty")).toBeNull();
  });

  it("while a new filter is answered the old rows stay, and the count says it is searching", () => {
    answer({ refreshing: true });
    renderMemory(["/memory?q=pipe"]);
    expect(screen.getAllByTestId("memory-item")).toHaveLength(1);
    expect(screen.getByTestId("memory-count").textContent).toBe("searching\u2026");
  });

  it("the filter goes to the address 250 ms after the last key, and is read back from it", () => {
    vi.useFakeTimers();
    answer();
    renderMemory(["/memory?sort=unverified"]);
    const input = screen.getByLabelText("filter memories") as HTMLInputElement;
    fireEvent.change(input, { target: { value: "ta" } });
    fireEvent.change(input, { target: { value: "tabs" } });
    act(() => void vi.advanceTimersByTime(249));
    expect(screen.getByTestId("where").textContent).toBe("/memory?sort=unverified");
    act(() => void vi.advanceTimersByTime(1));
    expect(screen.getByTestId("where").textContent).toBe("/memory?sort=unverified&q=tabs");
    cleanup();

    renderMemory(["/memory?q=tabs&scope=global"]);
    expect((screen.getByLabelText("filter memories") as HTMLInputElement).value).toBe("tabs");
    expect(vi.mocked(useMemories).mock.lastCall?.slice(0, 2)).toEqual(["global", "tabs"]);
  });

  describe("one project's memories", () => {
    const corpora = (...names: string[]) =>
      vi.mocked(fetchKbs).mockResolvedValue([
        { name: "memory", kind: "memory", memory_scope: "global" },
        { name: "notes", kind: "documents", memory_scope: null },
        { name: "sessions", kind: "sessions", memory_scope: "project" },
        ...names.map((name) => ({ name, kind: "memory", memory_scope: "project" })),
      ] as never);
    const project = () => vi.mocked(useMemories).mock.lastCall?.[5];
    const where = () => screen.getByTestId("where").textContent;
    afterEach(() => void vi.mocked(fetchKbs).mockResolvedValue([]));

    it("are chosen beside the scope, only when it is 'project'; leaving it forgets the choice", async () => {
      corpora("memory-alpha", "memory-beta");
      answer();
      renderMemory();
      expect(screen.queryByLabelText("project")).toBeNull();
      fireEvent.click(screen.getByTestId("memory-scope-project"));
      const select = (await screen.findByLabelText("project")) as HTMLSelectElement;
      expect(Array.from(select.options).map((o) => [o.value, o.textContent])).toEqual([
        ["", "Every project"],
        ["memory-alpha", "alpha"],
        ["memory-beta", "beta"],
      ]);
      expect(project()).toBeNull();
      fireEvent.change(select, { target: { value: "memory-beta" } });
      expect(where()).toBe("/memory?scope=project&project=memory-beta");
      expect(project()).toBe("memory-beta");
      fireEvent.click(screen.getByTestId("memory-scope-global"));
      expect(where()).toBe("/memory?scope=global");
      expect(project()).toBeNull();
    });

    it("are read back from the address, and an unknown name is every project", async () => {
      corpora("memory-alpha", "memory-beta");
      answer();
      renderMemory(["/memory?scope=project&project=memory-alpha"]);
      expect(((await screen.findByLabelText("project")) as HTMLSelectElement).value).toBe("memory-alpha");
      expect(project()).toBe("memory-alpha");
      cleanup();
      renderMemory(["/memory?scope=project&project=notes"]);
      expect(((await screen.findByLabelText("project")) as HTMLSelectElement).value).toBe("");
      expect(project()).toBeNull();
    });

    it("need no choice when there is one project", async () => {
      corpora("memory-alpha");
      answer();
      renderMemory(["/memory?scope=project&project=memory-alpha"]);
      await waitFor(() => expect(fetchKbs).toHaveBeenCalled());
      expect(screen.queryByLabelText("project")).toBeNull();
      expect(project()).toBe("memory-alpha");
    });
  });

  it("the chip of a corpus says whose memories these are", () => {
    answer();
    renderMemory(["/memory?kb=notes"]);
    expect(screen.getByTestId("memory-kb-lens").textContent).toContain("Only memories for");
    expect(screen.getByTestId("memory-kb-lens").textContent).toContain("notes");
    expect(vi.mocked(useMemories).mock.lastCall?.slice(3)).toEqual(["notes", "strongest", null]);
  });

  it("nothing found under a filter offers the way back to all of them", () => {
    answer({ hits: [] });
    renderMemory(["/memory?q=zzz&scope=project"]);
    fireEvent.click(screen.getByRole("button", { name: "Show all memories" }));
    expect(screen.getByTestId("where").textContent).toBe("/memory");
  });

  it("a failed load can be tried again", () => {
    const refresh = vi.fn();
    answer({ hits: [], error: "daemon unreachable", refresh });
    renderMemory();
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(refresh).toHaveBeenCalledTimes(1);
  });
});

describe("Memory route: keyboard", () => {
  afterEach(() => {
    cleanup();
    vi.clearAllMocks();
  });

  const titles = () => screen.getAllByRole("link", { name: /^Fact / });
  const stops = () => titles().map((t) => t.tabIndex);

  it("the list is one tab stop and the arrows move between the memories", () => {
    answer({ hits: many(3) });
    renderMemory();
    expect(stops()).toEqual([0, -1, -1]);
    titles()[0].focus();
    fireEvent.keyDown(titles()[0], { key: "ArrowDown" });
    expect(document.activeElement).toBe(titles()[1]);
    expect(stops()).toEqual([-1, 0, -1]);
    fireEvent.keyDown(titles()[1], { key: "End" });
    expect(document.activeElement).toBe(titles()[2]);
  });

  it("the more-actions button puts the keyboard in the strip, and Escape brings it back", () => {
    answer();
    renderMemory();
    const more = screen.getByRole("button", { name: "more actions" });
    expect(screen.getByTestId("memory-forget").tabIndex).toBe(-1);
    fireEvent.click(more);
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "pin" }));
    expect(screen.getByTestId("memory-forget").tabIndex).toBe(0);
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(more.getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement).toBe(more);
  });

  it("Forget on a desktop asks first", async () => {
    answer();
    renderMemory();
    fireEvent.click(screen.getByTestId("memory-forget"));
    expect(forgetMemory).not.toHaveBeenCalled();
    fireEvent.click(document.querySelector(".confirm__go")!);
    await waitFor(() => expect(forgetMemory).toHaveBeenCalledWith("mem", HIT.id));
  });
});

describe("Memory route: the statistics column", () => {
  afterEach(() => {
    cleanup();
    vi.clearAllMocks();
  });

  it("closes, and stays closed on the next visit", () => {
    answer();
    renderMemory();
    expect(screen.getByLabelText("memory stats")).toBeTruthy();
    fireEvent.click(screen.getByTestId("memory-rail-toggle"));
    expect(screen.queryByLabelText("memory stats")).toBeNull();
    cleanup();

    renderMemory();
    expect(screen.queryByLabelText("memory stats")).toBeNull();
    expect(screen.getByTestId("memory-rail-toggle").getAttribute("aria-expanded")).toBe("false");
  });

  it("names no fastest five when every score fades alike", () => {
    answer({ hits: many(3).map((h) => ({ ...h, decay_k: 0.01 })) });
    renderMemory();
    expect(within(screen.getByTestId("decay-rollup")).queryByRole("link")).toBeNull();
    expect(screen.getByTestId("decay-rollup").textContent).toContain("score halves every ~69d");
    cleanup();

    answer({ hits: many(3).map((h, i) => ({ ...h, decay_k: i === 1 ? 0.05 : 0.01 })) });
    renderMemory();
    const links = within(screen.getByTestId("decay-rollup")).getAllByRole("link");
    expect(links.map((l) => l.textContent)).toEqual(["Fact 1"]);
  });
});

// PH2-TRIAGE-A - the phone row: no hover strip, a 44 px Pin and More, and a sheet holding the rare verbs.
describe("Memory route - phone row (PH2-TRIAGE-A)", () => {
  const renderPhone = () => {
    const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    return render(
      <QueryClientProvider client={queryClient}>
        <ConfirmProvider>
          <MemoryRouter initialEntries={["/memory"]}>
            <Memory />
          </MemoryRouter>
        </ConfirmProvider>
      </QueryClientProvider>,
    );
  };

  beforeEach(() => {
    phone.on = true;
    answer({
      hits: [{ ...HIT, session_id: "s-1234567890ab" }],
    });
  });
  afterEach(() => {
    phone.on = false;
    cleanup();
    vi.clearAllMocks();
  });

  it("renders no hover strip and no inline Forget, but Pin (aria-pressed) and More", () => {
    const { container } = renderPhone();
    expect(container.querySelector(".kb-mem__strip")).toBeNull();
    expect(screen.queryByTestId("memory-forget")).toBeNull();
    expect(container.querySelector(".kb-mem__from-session")).toBeNull();
    const pin = screen.getByTestId("memory-pin");
    expect(pin.getAttribute("aria-pressed")).toBe("false");
    expect(pin.getAttribute("aria-label")).toBe("pin");
    expect(screen.getByTestId("memory-more").getAttribute("aria-label")).toBe("more actions");
  });

  it("the desktop route still renders the strip and no phone controls", () => {
    phone.on = false;
    const { container } = renderPhone();
    expect(container.querySelector(".kb-mem__strip")).not.toBeNull();
    expect(screen.queryByTestId("memory-pin")).toBeNull();
    expect(container.querySelector(".kb-mem__bar")).toBeNull();
  });

  it("Pin toggles aria-pressed and calls pinMemory with (kb, id)", async () => {
    renderPhone();
    fireEvent.click(screen.getByTestId("memory-pin"));
    await waitFor(() => expect(screen.getByTestId("memory-pin").getAttribute("aria-pressed")).toBe("true"));
    expect(pinMemory).toHaveBeenCalledWith("mem", HIT.id);
  });

  it("More opens a sheet with lineage, provenance, promote, origin session and forget; Escape closes it", () => {
    renderPhone();
    expect(screen.queryByRole("dialog", { name: "memory actions" })).toBeNull();
    fireEvent.click(screen.getByTestId("memory-more"));
    const sheet = screen.getByRole("dialog", { name: "memory actions" });
    for (const id of ["lineage", "provenance", "promote", "forget"])
      expect(sheet.querySelector(`[data-testid="memory-act-${id}"]`), id).not.toBeNull();
    // A link row is drawn through the route's own renderLink, so it has no testid: find it by its name.
    const origin = within(sheet).getByRole("link", { name: /Origin session/ });
    expect(origin.getAttribute("href")).toBe("/sessions?focus=s-1234567890ab");
    fireEvent.keyDown(sheet, { key: "Escape" });
    expect(screen.queryByRole("dialog", { name: "memory actions" })).toBeNull();
  });

  it("Forget asks first: cancel keeps the memory, confirm calls forgetMemory(kb, id) and refreshes", async () => {
    const refresh = vi.fn();
    answer({ refresh });
    const { container } = renderPhone();
    fireEvent.click(screen.getByTestId("memory-more"));
    fireEvent.click(screen.getByTestId("memory-act-forget"));
    await waitFor(() => expect(container.ownerDocument.querySelector(".confirm__go")).not.toBeNull());
    fireEvent.click(container.ownerDocument.querySelector(".confirm__cancel")!);
    await waitFor(() => expect(container.ownerDocument.querySelector(".confirm__go")).toBeNull());
    expect(forgetMemory).not.toHaveBeenCalled();

    fireEvent.click(screen.getByTestId("memory-more"));
    fireEvent.click(screen.getByTestId("memory-act-forget"));
    await waitFor(() => expect(container.ownerDocument.querySelector(".confirm__go")).not.toBeNull());
    fireEvent.click(container.ownerDocument.querySelector(".confirm__go")!);
    await waitFor(() => expect(forgetMemory).toHaveBeenCalledWith("mem", HIT.id));
    await waitFor(() => expect(refresh).toHaveBeenCalled());
  });

  it("the sheet's salience stepper PATCHes in 0.05 steps", async () => {
    vi.mocked(patchMemorySalience).mockResolvedValue(undefined as never);
    renderPhone();
    fireEvent.click(screen.getByTestId("memory-more"));
    fireEvent.click(screen.getByLabelText("raise salience"));
    await waitFor(() => expect(patchMemorySalience).toHaveBeenCalledWith("mem", HIT.id, 0.47));
  });

  it("the filter opens from a Search icon and the order from a Sort icon", () => {
    renderPhone();
    expect(screen.queryByLabelText("filter memories", { selector: "input" })).toBeNull();
    fireEvent.click(screen.getByTestId("memory-filter-toggle"));
    expect(screen.getByLabelText("filter memories", { selector: "input" })).toBeTruthy();
    fireEvent.click(screen.getByTestId("memory-sort"));
    fireEvent.click(screen.getByTestId("memory-sort-unverified"));
    expect(screen.getByTestId("memory-sort").getAttribute("aria-label")).toBe("order: unverified first");
  });

  it("an empty result is a StateCard that keeps the memory-empty hook", () => {
    answer({ hits: [] });
    renderPhone();
    const empty = screen.getByTestId("memory-empty");
    expect(empty.querySelector(".kb-statecard")).not.toBeNull();
  });
});
