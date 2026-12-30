// @vitest-environment jsdom
// CONV3 - whole-session find in the Conversation tab: with turns not loaded the rail asks the server
// (`conv_q`) and says what it searched; with every turn held it stays client-side.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

vi.mock("../../lib/toast", () => ({ toast: { err: vi.fn(), ok: vi.fn(), info: vi.fn() } }));
vi.mock("../clipboard", () => ({ tryWriteClipboardText: vi.fn(async () => true) }));
const detailMock = vi.hoisted(() => vi.fn());
vi.mock("../../hooks/useSessionHead", () => ({ useSessionHead: detailMock }));
vi.mock("../../components/ConfirmProvider", () => ({ useConfirmOptional: () => vi.fn(async () => true) }));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: [], loading: false }) }));
vi.mock("../useTerms", () => ({ useTerms: () => ({ terms: [{ id: "t1", pane_dead: false }], isLoading: false, isError: false }) }));

import { ConversationRail } from "./ConversationRail";
import { TermRailContext } from "./context";
import { resetBookmarksForTests } from "./convBookmarks";
import { NOTE_KEY_PREFIX, resetNotesForTests } from "./convNotes";
import { mirrorFind, mkRows, serverWindow, type FullText } from "./convServer.testkit";
import { clearDrafts } from "../drafts";

const NOW = 1_700_000_000;
const SID = "sid-1";
const tid = (i: number): string => `t-${i.toString(16).padStart(12, "0")}`;
const DEADLINE = { timeout: 4000 };

type FindMode = "ok" | "error" | "hang";
function serverFetch(all: ReturnType<typeof mkRows>, opts: { full?: FullText; mode?: FindMode } = {}) {
  const gen = `${NOW - 300}-${all.length}`;
  const f = vi.fn((url: string) => {
    const u = new URL(url, "http://x");
    const wantsFind = u.searchParams.get("conv_q") !== null;
    if (wantsFind && opts.mode === "hang") return new Promise(() => undefined);
    if (wantsFind && opts.mode === "error") return Promise.resolve({ ok: false, status: 500, json: async () => ({}) });
    const from = u.searchParams.get("conv_from");
    const limit = Number(u.searchParams.get("conv_limit") ?? "100");
    const w = serverWindow(all, gen, { from: from === null ? undefined : Number(from), limit });
    const find = mirrorFind(all, u.searchParams.get("conv_q"), u.searchParams.get("conv_q_in"), opts.full, u.searchParams.get("conv_q_end"));
    return Promise.resolve({
      ok: true,
      status: 200,
      json: async () => ({ kb: "demo", conversation: { schema: "conversation/1", unchanged: false, ...w, ...(find ? { find } : {}) } }),
    });
  });
  vi.stubGlobal("fetch", f);
  return f;
}
const findCalls = (f: ReturnType<typeof serverFetch>): URLSearchParams[] =>
  f.mock.calls.map(([u]) => new URL(String(u), "http://x").searchParams).filter((p) => p.get("conv_q") !== null);

function mount() {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <TermRailContext.Provider value={{ termId: "t1", harness: "claude", sid: SID }}>
        <ConversationRail />
      </TermRailContext.Provider>
    </QueryClientProvider>,
  );
}
async function search(text: string): Promise<void> {
  await screen.findAllByTestId("conv-row");
  if (!screen.queryByTestId("conv-search")) fireEvent.click(screen.getByTestId("conv-search-toggle"));
  fireEvent.change(screen.getByTestId("conv-search"), { target: { value: text } });
}
const caption = (): string => screen.getByTestId("conv-find-caption").textContent ?? "";

beforeEach(() => {
  localStorage.clear();
  resetBookmarksForTests(undefined);
  resetNotesForTests(undefined);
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
  resetNotesForTests(undefined);
});

describe("CONV3 whole-session find", () => {
  it("finds a word that only the full text of an UNLOADED turn carries, and says what it searched", async () => {
    // Turn 20 is on an older page; the word sits past the 240-char answer preview the wire carries.
    const full: FullText = { [tid(20)]: { answer: `${"filler ".repeat(60)}zebrafish at the very end` } };
    const f = serverFetch(mkRows(300), { full });
    mount();
    await search("zebrafish");
    await waitFor(() => expect(caption()).toContain("Searched all 300 turns on the server"), DEADLINE);
    expect(caption()).toBe("Searched all 300 turns on the server (full prompt and answer text): 1 match");
    expect(screen.getByTestId("conv-find-caption").getAttribute("data-lane")).toBe("server");
    expect(screen.getByTestId("conv-search-count").textContent).toBe("1 of 1");
    const hits = screen.getAllByTestId("conv-find-hit");
    expect(hits).toHaveLength(1);
    expect(hits[0].getAttribute("data-turn")).toBe(tid(20));
    expect(hits[0].textContent).toContain("#60");
    expect(hits[0].textContent).toContain("zebrafish");
    // The reader link opens the turn; the turn is not loaded, so there is no Show in list.
    expect(within(hits[0]).getByTestId("conv-find-open").getAttribute("href")).toContain(`turn=${tid(20)}`);
    expect(within(hits[0]).queryByTestId("conv-find-show")).toBeNull();
    // The request was the additive filter on the existing projection, one row, no generation.
    const [p] = findCalls(f);
    expect(p.get("fields")).toBe("conversation");
    expect(p.get("conv_q")).toBe("zebrafish");
    expect(p.get("conv_limit")).toBe("1");
    expect(p.get("conv_gen")).toBeNull();
    expect(p.get("conv_q_in")).toBeNull();
  });

  it("an excerpt is a text node, never markup", async () => {
    const full: FullText = { [tid(7)]: { prompt: "<img src=x onerror=alert(1)> zebrafish" } };
    serverFetch(mkRows(300), { full });
    mount();
    await search("zebrafish");
    await waitFor(() => expect(screen.getAllByTestId("conv-find-hit")).toHaveLength(1), DEADLINE);
    const hit = screen.getByTestId("conv-find-hit");
    expect(hit.querySelector("img")).toBeNull();
    expect(hit.textContent).toContain("<img src=x onerror=alert(1)> zebrafish");
  });

  it("Show in list appears only for a turn that is held, and lands on it", async () => {
    serverFetch(mkRows(300));
    mount();
    await search("synthetic prompt 250");
    await waitFor(() => expect(screen.getAllByTestId("conv-find-hit")).toHaveLength(1), DEADLINE);
    const hit = screen.getByTestId("conv-find-hit");
    expect(hit.getAttribute("data-turn")).toBe(tid(250));
    fireEvent.click(within(hit).getByTestId("conv-find-show"));
    // The hit is the current match (the list scrolls to it; a windowed row may not be mounted here).
    expect(screen.getByTestId("conv-find-hit").getAttribute("aria-current")).toBe("true");
    expect(screen.getByTestId("conv-search-count").textContent).toBe("1 of 1");
  });

  it("Prev and Next step through the hits, wrapping", async () => {
    serverFetch(mkRows(300));
    mount();
    await search("synthetic prompt 29");
    await waitFor(() => expect(screen.getAllByTestId("conv-find-hit")).toHaveLength(11), DEADLINE);
    const current = (): string | null => screen.getAllByTestId("conv-find-hit").find((h) => h.getAttribute("aria-current") === "true")?.getAttribute("data-turn") ?? null;
    expect(screen.getByTestId("conv-search-count").textContent).toBe("1 of 11");
    const first = current();
    expect(first).toBe(tid(299));
    fireEvent.click(screen.getByTestId("conv-search-next"));
    expect(screen.getByTestId("conv-search-count").textContent).toBe("2 of 11");
    expect(current()).toBe(tid(298));
    fireEvent.click(screen.getByTestId("conv-search-prev"));
    fireEvent.click(screen.getByTestId("conv-search-prev"));
    expect(screen.getByTestId("conv-search-count").textContent).toBe("11 of 11");
    expect(current()).toBe(tid(29));
  });

  it("caps the listed hits at the server's 100 and says so", async () => {
    serverFetch(mkRows(300));
    mount();
    await search("synthetic");
    await waitFor(() => expect(caption()).toContain("matches"), DEADLINE);
    expect(caption()).toBe("Searched all 300 turns on the server (full prompt and answer text): 300 matches (showing the newest 100)");
    const listed = (): (string | null)[] => screen.getAllByTestId("conv-find-hit").map((h) => h.getAttribute("data-turn"));
    expect(listed()).toHaveLength(100);
    // The first match is the newest turn, not the newest of the oldest hundred.
    expect(listed()[0]).toBe(tid(300));
    fireEvent.click(screen.getByTestId("conv-order"));
    await waitFor(() => expect(caption()).toContain("(showing the oldest 100)"), DEADLINE);
    expect(listed()[0]).toBe(tid(1));
  });

  it("Mine only asks for prompt text only and the caption says so", async () => {
    const f = serverFetch(mkRows(300));
    mount();
    await search("synthetic answer 5");
    await waitFor(() => expect(caption()).toContain("full prompt and answer text"), DEADLINE);
    expect(screen.getByTestId("conv-search-count").textContent).not.toBe("0 matches");
    fireEvent.click(screen.getByTestId("conv-filter-mine"));
    await waitFor(() => expect(caption()).toContain("prompt text only"), DEADLINE);
    expect(caption()).toBe("Searched all 300 turns on the server (prompt text only): 0 matches");
    expect(findCalls(f).some((p) => p.get("conv_q_in") === "prompt")).toBe(true);
    expect(findCalls(f).filter((p) => p.get("conv_q_in") === null).length).toBeGreaterThan(0);
  });

  it("a note that matches joins the hit list, held or not, and is never sent", async () => {
    localStorage.setItem(`${NOTE_KEY_PREFIX}${SID}`, JSON.stringify({ [tid(5)]: "remember the zebrafish idea", [tid(290)]: "also zebrafish here" }));
    const f = serverFetch(mkRows(300), { full: { [tid(20)]: { answer: "a zebrafish answer" } } });
    mount();
    await search("zebrafish");
    await waitFor(() => expect(screen.getAllByTestId("conv-find-hit")).toHaveLength(3), DEADLINE);
    const hits = screen.getAllByTestId("conv-find-hit");
    // The newest first, as the list; a noted turn that is not loaded has none and lists last.
    expect(hits.map((h) => h.getAttribute("data-turn"))).toEqual([tid(290), tid(20), tid(5)]);
    expect(hits.map((h) => h.getAttribute("data-field"))).toEqual(["note", "answer", "note"]);
    expect(hits[2].textContent).toContain("Turn not loaded");
    expect(hits[2].textContent).toContain("remember the zebrafish idea");
    expect(hits[0].textContent).toContain("#870");
    expect(caption()).toContain("3 matches");
    expect(JSON.stringify(f.mock.calls)).not.toContain("remember the zebrafish idea");
  });

  it("while the server answers the caption says it is searching, never a silent partial", async () => {
    serverFetch(mkRows(300), { mode: "hang" });
    mount();
    await search("zebrafish");
    await waitFor(() => expect(screen.getByTestId("conv-find-note").textContent).toBe("Searching all 300 turns on the server…"), DEADLINE);
    await new Promise((r) => setTimeout(r, 400));
    expect(screen.getByTestId("conv-find-note").getAttribute("data-lane")).toBe("pending");
    expect(screen.getByTestId("conv-search-count").textContent).toBe("Searching…");
    expect(screen.queryByTestId("conv-find-results")).toBeNull();
  });

  it("a failed server search says so and falls back to the loaded excerpts, named as such", async () => {
    serverFetch(mkRows(300), { mode: "error" });
    mount();
    await search("synthetic prompt 250");
    await waitFor(() => expect(screen.getByTestId("conv-find-note").getAttribute("data-lane")).toBe("error"), DEADLINE);
    expect(screen.getByTestId("conv-find-note").textContent).toBe(
      "Could not search the whole session on the server. Showing matches in the 100 loaded turns only (excerpts).",
    );
    expect(screen.getByTestId("conv-search-count").textContent).toBe("1 of 1");
    expect(screen.queryByTestId("conv-find-results")).toBeNull();
  });

  it("one character is searched over the loaded turns with the limit named, and sends nothing", async () => {
    const f = serverFetch(mkRows(300));
    mount();
    await search("5");
    expect(screen.getByTestId("conv-find-caption").getAttribute("data-lane")).toBe("short");
    expect(caption()).toBe("Searched 100 of 300 loaded turns (excerpts). Type 2 or more characters to search the whole session.");
    await new Promise((r) => setTimeout(r, 400));
    expect(findCalls(f)).toHaveLength(0);
  });

  it("with every turn held the find is client-side, says so, and sends no find request", async () => {
    const f = serverFetch(mkRows(3));
    mount();
    await search("prompt 2");
    expect(caption()).toBe("Searched all 3 loaded turns (excerpts)");
    expect(screen.getByTestId("conv-find-caption").getAttribute("data-lane")).toBe("client");
    expect(screen.getByTestId("conv-search-count").textContent).toBe("1 of 1");
    expect(screen.queryByTestId("conv-find-results")).toBeNull();
    await new Promise((r) => setTimeout(r, 400));
    expect(findCalls(f)).toHaveLength(0);
  });

  it("clearing the query clears the caption and the hit list", async () => {
    serverFetch(mkRows(300));
    mount();
    await search("synthetic prompt 250");
    await waitFor(() => expect(screen.getAllByTestId("conv-find-hit")).toHaveLength(1), DEADLINE);
    fireEvent.change(screen.getByTestId("conv-search"), { target: { value: "" } });
    expect(screen.queryByTestId("conv-find-caption")).toBeNull();
    expect(screen.queryByTestId("conv-find-results")).toBeNull();
  });
});
