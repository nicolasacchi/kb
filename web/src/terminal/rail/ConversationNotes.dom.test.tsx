// @vitest-environment jsdom
// CONV3 - browser-local turn notes in the Conversation tab: add, edit, delete, caps, the Bookmarks
// pill, search, and the privacy rule (no request ever carries a note).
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
import { TermRailContext, type TermRailContextValue } from "./context";
import { resetBookmarksForTests } from "./convBookmarks";
import { MAX_NOTES_PER_SESSION, MAX_NOTE_CHARS, NOTE_KEY_PREFIX, resetNotesForTests } from "./convNotes";
import { mirrorFind, mkRows, serverWindow } from "./convServer.testkit";
import { clearDrafts } from "../drafts";

const NOW = 1_700_000_000;
const SID = "sid-1";
const KEY = `${NOTE_KEY_PREFIX}${SID}`;
const tid = (i: number): string => `t-${i.toString(16).padStart(12, "0")}`;

function serverFetch(all: ReturnType<typeof mkRows>) {
  const gen = `${NOW - 300}-${all.length}`;
  const f = vi.fn(async (url: string) => {
    const u = new URL(url, "http://x");
    const from = u.searchParams.get("conv_from");
    const limit = Number(u.searchParams.get("conv_limit") ?? "100");
    const w = serverWindow(all, gen, { from: from === null ? undefined : Number(from), limit });
    const find = mirrorFind(all, u.searchParams.get("conv_q"), u.searchParams.get("conv_q_in"));
    return {
      ok: true,
      status: 200,
      json: async () => ({ kb: "demo", conversation: { schema: "conversation/1", unchanged: false, ...w, ...(find ? { find } : {}) } }),
    };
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

const toggle = (i: number): HTMLElement => screen.getAllByTestId("conv-note-toggle")[i];
const rowTurns = (): string[] => screen.getAllByTestId("conv-row").map((r) => r.getAttribute("data-turn") ?? "");
const stored = (): Record<string, string> | null => {
  const raw = localStorage.getItem(KEY);
  return raw === null ? null : (JSON.parse(raw) as Record<string, string>);
};
function writeNote(i: number, text: string): void {
  fireEvent.click(toggle(i));
  fireEvent.change(screen.getByTestId("conv-note-input"), { target: { value: text } });
  fireEvent.click(screen.getByTestId("conv-note-save"));
}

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

describe("CONV3 turn notes", () => {
  it("adds, edits and deletes a note; it is stored as turn id -> text and nothing is requested", async () => {
    const f = serverFetch(mkRows(3));
    mount();
    await screen.findAllByTestId("conv-row");
    const calls = f.mock.calls.length;
    expect(toggle(1).getAttribute("aria-pressed")).toBe("false");
    expect(toggle(1).getAttribute("aria-label")).toBe("Add note to turn 6");
    expect(screen.queryByTestId("conv-note-editor")).toBeNull();

    writeNote(1, "  check the retry path  ");
    expect(screen.queryByTestId("conv-note-editor")).toBeNull();
    expect(within(screen.getAllByTestId("conv-row")[1]).getByTestId("conv-note-text").textContent).toBe("check the retry path");
    expect(toggle(1).getAttribute("aria-pressed")).toBe("true");
    expect(toggle(1).getAttribute("aria-label")).toBe("Edit note on turn 6");
    expect(stored()).toEqual({ [tid(2)]: "check the retry path" });

    // Edit: the editor opens on the stored text.
    fireEvent.click(toggle(1));
    const input = screen.getByTestId("conv-note-input") as HTMLTextAreaElement;
    expect(input.value).toBe("check the retry path");
    fireEvent.change(input, { target: { value: "retry path checked" } });
    fireEvent.click(screen.getByTestId("conv-note-save"));
    expect(screen.getByTestId("conv-note-text").textContent).toBe("retry path checked");
    expect(stored()).toEqual({ [tid(2)]: "retry path checked" });

    // Delete removes the note, the stored key and the pressed state.
    fireEvent.click(toggle(1));
    fireEvent.click(screen.getByTestId("conv-note-delete"));
    expect(screen.queryByTestId("conv-note-text")).toBeNull();
    expect(toggle(1).getAttribute("aria-pressed")).toBe("false");
    expect(localStorage.getItem(KEY)).toBeNull();
    expect(f.mock.calls.length).toBe(calls);
  });

  it("no request carries a note: no URL and no body mentions it", async () => {
    const f = serverFetch(mkRows(3));
    mount();
    await screen.findAllByTestId("conv-row");
    writeNote(0, "private-marker-text");
    const seen = JSON.stringify(f.mock.calls);
    expect(seen).not.toContain("private-marker-text");
    expect(Object.keys(localStorage).every((k) => k.startsWith("kb-term-conv-notes"))).toBe(true);
  });

  it("Escape cancels without saving; Cancel does too; the counter and the length bound are on the field", async () => {
    serverFetch(mkRows(3));
    mount();
    await screen.findAllByTestId("conv-row");
    fireEvent.click(toggle(0));
    const input = screen.getByTestId("conv-note-input") as HTMLTextAreaElement;
    expect(input.maxLength).toBe(MAX_NOTE_CHARS);
    expect(screen.getByTestId("conv-note-count").textContent).toBe(`0/${MAX_NOTE_CHARS}`);
    fireEvent.change(input, { target: { value: "draft" } });
    expect(screen.getByTestId("conv-note-count").textContent).toBe(`5/${MAX_NOTE_CHARS}`);
    expect(screen.queryByTestId("conv-note-delete")).toBeNull();
    fireEvent.keyDown(input, { key: "Escape" });
    expect(screen.queryByTestId("conv-note-editor")).toBeNull();
    expect(localStorage.getItem(KEY)).toBeNull();
    fireEvent.click(toggle(0));
    fireEvent.change(screen.getByTestId("conv-note-input"), { target: { value: "draft" } });
    fireEvent.click(screen.getByTestId("conv-note-cancel"));
    expect(screen.queryByTestId("conv-note-editor")).toBeNull();
    expect(localStorage.getItem(KEY)).toBeNull();
  });

  it("saving empty text deletes the note", async () => {
    serverFetch(mkRows(3));
    mount();
    await screen.findAllByTestId("conv-row");
    writeNote(0, "something");
    expect(stored()).not.toBeNull();
    writeNote(0, "   ");
    expect(screen.queryByTestId("conv-note-text")).toBeNull();
    expect(localStorage.getItem(KEY)).toBeNull();
  });

  it("a presumed binding gets no note control and no stored key", async () => {
    serverFetch(mkRows(3));
    mount({ presumed: true });
    await screen.findAllByTestId("conv-row");
    expect(screen.queryAllByTestId("conv-note-toggle")).toHaveLength(0);
    expect(Object.keys(localStorage).filter((k) => k.startsWith("kb-term-conv-notes"))).toEqual([]);
  });

  it("notes survive a remount (reload) of the rail", async () => {
    serverFetch(mkRows(3));
    const first = mount();
    await screen.findAllByTestId("conv-row");
    writeNote(2, "keep me");
    first.unmount();
    resetNotesForTests(undefined);
    mount();
    await screen.findAllByTestId("conv-row");
    expect(screen.getByTestId("conv-note-text").textContent).toBe("keep me");
    expect(toggle(2).getAttribute("aria-pressed")).toBe("true");
  });

  it("the 101st note is refused with the limit said; editing an existing note at the cap still works", async () => {
    const seeded: Record<string, string> = {};
    for (let i = 0; i < MAX_NOTES_PER_SESSION - 1; i += 1) seeded[tid(1000 + i)] = `n${i}`;
    seeded[tid(1)] = "mine";
    localStorage.setItem(KEY, JSON.stringify(seeded));
    serverFetch(mkRows(3));
    mount();
    await screen.findAllByTestId("conv-row");
    expect(screen.getByTestId("conv-note-cap").textContent).toContain("Note limit reached (100)");
    writeNote(1, "one too many");
    expect(screen.getByTestId("conv-note-error").textContent).toBe("Note limit reached (100)");
    expect(screen.getByTestId("conv-note-editor")).toBeTruthy();
    expect(Object.keys(stored() ?? {})).toHaveLength(MAX_NOTES_PER_SESSION);
    expect(stored()?.[tid(2)]).toBeUndefined();
    fireEvent.click(screen.getByTestId("conv-note-cancel"));
    writeNote(0, "edited at the cap");
    expect(stored()?.[tid(1)]).toBe("edited at the cap");
  });

  it("the Bookmarks pill is starred OR noted: it counts, lists and names both", async () => {
    serverFetch(mkRows(4));
    mount();
    await screen.findAllByTestId("conv-row");
    fireEvent.click(screen.getAllByTestId("conv-bookmark")[0]);
    expect(screen.getByTestId("conv-filter-bookmarks").getAttribute("title")).toBe("Bookmarked turns (1)");
    writeNote(2, "noted only");
    const pill = screen.getByTestId("conv-filter-bookmarks");
    expect(pill.getAttribute("aria-label")).toBe("Bookmarks (2)");
    expect(pill.getAttribute("title")).toBe("Bookmarked or noted turns (2)");
    fireEvent.click(pill);
    expect(rowTurns()).toEqual([tid(1), tid(3)]);
    expect(screen.getByText("noted only")).toBeTruthy();
  });

  it("a noted turn that is not loaded is counted, named as missing, and Load all brings it in", async () => {
    localStorage.setItem(KEY, JSON.stringify({ [tid(5)]: "old turn note", [tid(120)]: "held turn note" }));
    serverFetch(mkRows(130));
    mount();
    await screen.findAllByTestId("conv-row");
    expect(screen.getByTestId("conv-filter-bookmarks").getAttribute("aria-label")).toBe("Bookmarks (2)");
    fireEvent.click(screen.getByTestId("conv-filter-bookmarks"));
    expect(rowTurns()).toEqual([tid(120)]);
    expect(screen.getByTestId("conv-bm-missing").textContent).toContain("1 bookmarked or noted turn not loaded");
    fireEvent.click(screen.getByTestId("conv-bm-load-all"));
    await waitFor(() => expect(screen.getByTestId("conv-loaded").textContent).toBe("130 of 130 turns loaded"));
    expect(rowTurns()).toEqual([tid(5), tid(120)]);
  });

  it("search matches note text, also under Mine only, which still hides the answer excerpts", async () => {
    serverFetch(mkRows(3));
    mount();
    await screen.findAllByTestId("conv-row");
    writeNote(1, "ask about the zebra later");
    fireEvent.click(screen.getByTestId("conv-search-toggle"));
    fireEvent.change(screen.getByTestId("conv-search"), { target: { value: "zebra" } });
    expect(screen.getByTestId("conv-search-count").textContent).toBe("1 of 1");
    expect(screen.getAllByTestId("conv-row")[1].getAttribute("data-match")).toBe("current");
    fireEvent.click(screen.getByTestId("conv-filter-mine"));
    expect(screen.getByTestId("conv-search-count").textContent).toBe("1 of 1");
    expect(screen.getAllByTestId("conv-row")[1].textContent).not.toContain("synthetic answer 2");
    // The note is still shown while the answer excerpt is hidden.
    expect(screen.getByTestId("conv-note-text").textContent).toBe("ask about the zebra later");
  });
});

describe("an unsaved note and the find query (drafts.ts)", () => {
  it("come back where they were without taking the focus; Escape ends the note", async () => {
    serverFetch(mkRows(3));
    const one = mount();
    await screen.findAllByTestId("conv-row");
    fireEvent.click(toggle(1));
    fireEvent.change(screen.getByTestId("conv-note-input"), { target: { value: "half a note" } });
    fireEvent.click(screen.getByTestId("conv-search-toggle"));
    fireEvent.change(screen.getByTestId("conv-search"), { target: { value: "synthetic" } });
    one.unmount();
    const two = mount();
    const field = (await screen.findByTestId("conv-note-input")) as HTMLTextAreaElement;
    expect(field.value).toBe("half a note");
    expect(screen.getAllByTestId("conv-row")[1].contains(field)).toBe(true);
    expect((screen.getByTestId("conv-search") as HTMLInputElement).value).toBe("synthetic");
    expect(document.activeElement).toBe(document.body);
    expect(stored()).toBeNull();
    fireEvent.keyDown(field, { key: "Escape" });
    two.unmount();
    mount();
    await screen.findAllByTestId("conv-row");
    expect(screen.queryByTestId("conv-note-editor")).toBeNull();
  });
});
