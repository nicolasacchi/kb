// @vitest-environment jsdom
//
// The notes page: one tab stop for the whole list, a filter that says what it
// hides, and an open note that takes the keyboard and gives it back.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, useLocation } from "react-router-dom";
import NotesRoute from "./notes";
import type { NoteSummary } from "../api/notes";

const h = vi.hoisted(() => ({
  notes: [] as unknown[],
  create: vi.fn(),
  whenReadable: vi.fn(async () => undefined),
}));

vi.mock("../hooks/useNotes", () => ({
  useNotes: () => ({
    notes: h.notes,
    statuses: [],
    loading: false,
    error: null,
    byScope: new Map(),
    refresh: vi.fn(),
    create: h.create,
    whenReadable: h.whenReadable,
  }),
  useScopeNotes: () => ({ notepad: null, adhoc: [], loading: false }),
}));
vi.mock("../hooks/useKbs", () => ({
  useKbs: () => ({
    data: [
      { name: "agent-notes", kind: "memory", memory_scope: "global" },
      { name: "docs", kind: "documents", memory_scope: null },
    ],
  }),
}));
vi.mock("../hooks/useIsMobile", () => ({ useIsMobile: () => false }));
vi.mock("../components/NoteEditor", () => ({
  default: ({ id, startEditing }: { id: string; startEditing?: boolean }) => (
    <div data-testid="editor">{`${id}${startEditing ? " editing" : ""}`}</div>
  ),
}));

const note = (id: string, over: Partial<NoteSummary> = {}): NoteSummary => ({
  id,
  kb: "docs",
  title: `Note ${id}`,
  folder: "",
  source_relative: `${id}.md`,
  is_notepad: false,
  tags: [],
  task_done: 0,
  task_total: 0,
  ...over,
});

const mount = (url = "/notes") =>
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <MemoryRouter initialEntries={[url]}>
        <NotesRoute />
      </MemoryRouter>
    </QueryClientProvider>,
  );
const Where = () => <output data-testid="where">{useLocation().search}</output>;
const rows = () => screen.getAllByRole("button", { name: /^Note / });

beforeEach(() => {
  h.notes = [note("b", { folder: "work" }), note("a", { updated_at: 20 }), note("c", { updated_at: 10 })];
});
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("notes page", () => {
  it("is one tab stop, and the arrows follow the drawn order across folders", () => {
    mount();
    expect(rows().map((r) => r.dataset.noteId)).toEqual(["a", "c", "b"]);
    expect(rows().map((r) => r.tabIndex)).toEqual([0, -1, -1]);
    rows()[0].focus();
    fireEvent.keyDown(rows()[0], { key: "ArrowDown" });
    fireEvent.keyDown(rows()[1], { key: "ArrowDown" });
    expect(document.activeElement).toBe(rows()[2]);
    expect(rows().map((r) => r.tabIndex)).toEqual([-1, -1, 0]);
  });

  it("opening a note moves the keyboard to it, and Escape brings it back to its row", () => {
    mount();
    expect(screen.queryByTestId("editor")).toBeNull();
    fireEvent.click(rows()[1]);
    const open = screen.getByLabelText("open note");
    expect(document.activeElement).toBe(open);
    expect(rows()[1].getAttribute("aria-current")).toBe("true");
    fireEvent.keyDown(open, { key: "Escape" });
    expect(document.activeElement).toBe(rows()[1]);
  });

  it("a filter that hides every note says so and offers them back", () => {
    mount();
    fireEvent.change(screen.getByLabelText("Search notes"), { target: { value: "zzz" } });
    expect(screen.queryByText("No notes yet")).toBeNull();
    expect(screen.getByText("3 notes are hidden by the search.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Show all notes" }));
    expect(rows()).toHaveLength(3);
  });

  it("a new note opens in its editor as soon as it can be read", async () => {
    h.create.mockResolvedValueOnce({ id: "fresh", path: "fresh.md", is_notepad: false });
    mount();
    fireEvent.click(screen.getByRole("button", { name: "New note" }));
    await waitFor(() => expect(screen.getByTestId("editor").textContent).toBe("fresh editing"));
    expect(h.whenReadable).toHaveBeenCalledWith("docs", "fresh");
  });

  it("says the corpus once, a folder only when there is one, and has one New note", () => {
    const { container } = mount();
    expect([...container.querySelectorAll(".kb-notes__kb-head")].map((e) => e.textContent)).toEqual(["docs"]);
    expect([...container.querySelectorAll(".kb-notes__scope-head")].map((e) => e.textContent)).toEqual(["work"]);
    expect(container.textContent).not.toContain("(root)");
    expect(screen.queryByText(/Start notepad/)).toBeNull();
    // No status to choose: the filter beside "all" is not drawn.
    expect(screen.queryByRole("group", { name: "status filter" })).toBeNull();
  });

  it("leads to the private notes on documents, with no count of them", () => {
    mount();
    const link = screen.getByRole("link", { name: "Private notes on documents" });
    expect(link.getAttribute("href")).toBe("/review-notes");
  });

  it("leads back to the Library", () => {
    mount("/notes?kb=docs");
    expect(screen.getByRole("link", { name: "Library" }).getAttribute("href")).toMatch(/^\/(\?kb=docs)?$/);
  });

  it("?new=1 writes one note in that folder, once, and does not stay in the address", async () => {
    h.create.mockResolvedValue({ id: "fresh", path: "work/fresh.md", is_notepad: false });
    render(
      <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
        <MemoryRouter initialEntries={["/notes?kb=docs&folder=work&new=1"]}>
          <NotesRoute />
          <Where />
        </MemoryRouter>
      </QueryClientProvider>,
    );
    await waitFor(() => expect(screen.getByTestId("editor").textContent).toBe("fresh editing"));
    expect(h.create).toHaveBeenCalledTimes(1);
    expect(h.create).toHaveBeenCalledWith("docs", expect.objectContaining({ folder: "work" }));
    const at = new URLSearchParams(screen.getByTestId("where").textContent ?? "");
    expect(at.get("new")).toBeNull();
    expect(at.get("focus")).toBe("docs:fresh");
  });
});
