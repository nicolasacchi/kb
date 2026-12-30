// @vitest-environment jsdom
//
// A reading list's page: one tab stop with arrows between the entries, a title
// the keyboard can rename, and a removed entry that comes back with one tap.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import ListDetailRoute from "./listDetail";
import ConfirmProvider from "../components/ConfirmProvider";
import { __resetToasts, peekToasts } from "../lib/toast";
import type { ListEntry, ListSummary } from "../api/client";

const h = vi.hoisted(() => ({
  entries: [] as unknown[],
  addEntry: vi.fn(),
  removeEntry: vi.fn(async () => true),
  setReadOverride: vi.fn(async () => undefined),
}));

const screenOf = vi.hoisted(() => ({ phone: false }));
vi.mock("../hooks/useIsMobile", () => ({ useIsMobile: () => screenOf.phone }));
vi.mock("../hooks/useLists", () => ({
  useListDetail: () => ({
    list: LIST,
    entries: h.entries,
    loading: false,
    error: null,
    addEntry: h.addEntry,
    updateNote: vi.fn(async () => undefined),
    setReadOverride: h.setReadOverride,
    moveBy: vi.fn(async () => undefined),
    moveBefore: vi.fn(async () => undefined),
    removeEntry: h.removeEntry,
    patchHeader: vi.fn(async () => undefined),
    removeList: vi.fn(async () => undefined),
  }),
}));

const LIST = {
  id: "l1",
  kb: "docs",
  title: "Before Friday",
  pinned: false,
  archived: false,
  entry_count: 3,
  read_count: 0,
  in_progress_count: 0,
  remaining_minutes: 9,
} as unknown as ListSummary;

const entry = (n: number, over: Partial<ListEntry> = {}): ListEntry => ({
  kb: "docs",
  id: `e${n}`,
  list_id: "l1",
  artifact_id: `a${n}`,
  position: n,
  read_state: "unread",
  title: `Doc ${n}`,
  source_relative: `${n}.html`,
  created_at: 0,
  updated_at: 0,
  ...over,
});

const mount = () =>
  render(
    <ConfirmProvider>
      <MemoryRouter initialEntries={["/lists/docs/l1"]}>
        <Routes>
          <Route path="/lists/:kb/:id" element={<ListDetailRoute />} />
        </Routes>
      </MemoryRouter>
    </ConfirmProvider>,
  );
const rows = () => screen.getAllByTestId("list-entry");

beforeEach(() => {
  h.entries = [entry(0), entry(1, { note: "the end first", read_override: "read", read_state: "read" }), entry(2)];
});
afterEach(() => {
  screenOf.phone = false;
  cleanup();
  __resetToasts();
  vi.clearAllMocks();
});

describe("reading list page", () => {
  it("is one tab stop; the arrows move between the entries and leave Alt+arrow to the reorder", () => {
    mount();
    expect(rows().map((r) => r.tabIndex)).toEqual([0, -1, -1]);
    rows()[0].focus();
    fireEvent.keyDown(rows()[0], { key: "ArrowDown" });
    expect(document.activeElement).toBe(rows()[1]);
    expect(rows().map((r) => r.tabIndex)).toEqual([-1, 0, -1]);
    fireEvent.keyDown(rows()[1], { key: "ArrowDown", altKey: true });
    expect(document.activeElement).toBe(rows()[1]);
  });

  it("the title is renamed from a button", () => {
    mount();
    fireEvent.click(screen.getByRole("button", { name: "Before Friday" }));
    expect((screen.getByLabelText("list title") as HTMLInputElement).value).toBe("Before Friday");
  });

  it("Undo puts a removed entry back where it was, with its note and its read mark", async () => {
    h.addEntry.mockResolvedValueOnce(entry(1, { id: "e9" }));
    mount();
    fireEvent.click(screen.getAllByRole("button", { name: "remove entry" })[1]);
    await waitFor(() => expect(peekToasts()).toHaveLength(1));
    expect(h.removeEntry).toHaveBeenCalledWith("e1");
    peekToasts()[0].action!.onClick();
    await waitFor(() => expect(h.setReadOverride).toHaveBeenCalledWith("e9", "read"));
    expect(h.addEntry).toHaveBeenCalledWith({
      artifact_id: "a1",
      anchor: null,
      note: "the end first",
      position: 1,
    });
  });

  it("offers no Undo for a document that left the kb, and says nothing when the removal failed", async () => {
    h.entries = [entry(0, { tombstone: true, source_relative: undefined })];
    mount();
    fireEvent.click(screen.getByRole("button", { name: "remove entry" }));
    await waitFor(() => expect(peekToasts()).toHaveLength(1));
    expect(peekToasts()[0].action).toBeUndefined();

    __resetToasts();
    h.removeEntry.mockResolvedValueOnce(false);
    fireEvent.click(screen.getByRole("button", { name: "remove entry" }));
    await waitFor(() => expect(h.removeEntry).toHaveBeenCalledTimes(2));
    await Promise.resolve();
    expect(peekToasts()).toHaveLength(0);
  });

  it("has one filled button, marks the next document, and keeps the rest behind Add document and ...", () => {
    const { container } = mount();
    expect(container.querySelectorAll(".kb-lists__go")).toHaveLength(1);
    expect(screen.getByRole("link", { name: "Continue reading" })).toBeTruthy();
    expect(container.querySelectorAll(".kb-listd__next")).toHaveLength(1);
    expect(screen.queryByLabelText("add entry")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Add document" }));
    expect(screen.getByLabelText("add entry")).toBeTruthy();
    for (const rare of ["Delete list", "Export as JSON", "Open as board"]) expect(screen.queryByText(rare)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "more actions" }));
    for (const rare of ["Delete list", "Export as JSON", "Open as board"]) expect(screen.getByText(rare)).toBeTruthy();
  });

  it("on a phone the field opens beside its button, under the list", () => {
    screenOf.phone = true;
    mount();
    fireEvent.click(screen.getByRole("button", { name: "Add document" }));
    const field = screen.getByLabelText("add entry");
    expect(rows()[2].compareDocumentPosition(field) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(document.activeElement).toBe(field);
  });

  it.each([true, false])("an empty list has the field open, without the keyboard and without a button that does nothing (phone: %s)", (phone) => {
    screenOf.phone = phone;
    h.entries = [];
    mount();
    expect(document.activeElement).not.toBe(screen.getByLabelText("add entry"));
    expect(screen.queryByRole("button", { name: "Add document" })).toBeNull();
  });
});
