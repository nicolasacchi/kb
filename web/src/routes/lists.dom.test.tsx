// @vitest-environment jsdom
//
// The page Lists: one next document with the one filled button, then every list as a short row. No door of its own, so
// it says the way back to the Library.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import ListsRoute from "./lists";
import { rememberList } from "../lib/lastList";
import type { ListEntry, ListSummary } from "../api/client";

const list = (id: string, title: string, over: Partial<ListSummary> = {}): ListSummary =>
  ({
    id,
    kb: "docs",
    title,
    pinned: false,
    archived: false,
    entry_count: 2,
    read_count: 0,
    in_progress_count: 0,
    remaining_minutes: 9,
    ...over,
  }) as unknown as ListSummary;

const h = vi.hoisted(() => ({ pinned: [] as unknown[], active: [] as unknown[] }));

vi.mock("../hooks/useIsMobile", () => ({ useIsMobile: () => false }));
vi.mock("../hooks/useKbs", () => ({ useKbs: () => ({ data: [] }) }));
vi.mock("../hooks/useDocumentKb", () => ({ useDocumentKb: () => "docs", useNavKb: () => "docs" }));
vi.mock("../hooks/useLists", () => ({
  useLists: () => ({
    pinned: h.pinned,
    active: h.active,
    archived: [],
    loading: false,
    error: null,
    create: vi.fn(),
    setPinned: vi.fn(),
    setArchived: vi.fn(),
    refresh: vi.fn(),
  }),
  useListDetail: (kb: string, id: string) => ({
    entries: [
      {
        kb,
        id: `${id}-e`,
        list_id: id,
        artifact_id: "a",
        position: 0,
        read_state: "unread",
        title: `Next of ${id}`,
        source_relative: "a.html",
        est_minutes: 4,
      } as unknown as ListEntry,
    ],
    loading: false,
    error: null,
  }),
}));

const mount = () =>
  render(
    <MemoryRouter initialEntries={["/lists"]}>
      <ListsRoute />
    </MemoryRouter>,
  );

afterEach(() => {
  cleanup();
  localStorage.clear();
  h.pinned = [];
  h.active = [];
});

describe("Lists", () => {
  it("offers the next document of the first unfinished list, with the page's one filled button", () => {
    h.active = [list("done", "All done", { read_count: 2 }), list("fri", "Before Friday")];
    const { container } = mount();
    expect(screen.getByText("Next of fri")).toBeTruthy();
    expect(screen.getByText("Before Friday, 1 of 2, about 4 min")).toBeTruthy();
    expect(container.querySelectorAll(".kb-lists__go")).toHaveLength(1);
    expect(screen.getByRole("link", { name: "Continue reading" }).getAttribute("href")).toContain("/a/docs/a.html");
  });

  it("offers the list that was looked at last", () => {
    h.active = [list("one", "One"), list("two", "Two")];
    rememberList("docs", "two");
    mount();
    expect(screen.getByText("Next of two")).toBeTruthy();
    expect(screen.queryByText("Next of one")).toBeNull();
  });

  it("is one run of rows, pinned first, with no group headings", () => {
    h.pinned = [list("p", "Pinned one", { pinned: true })];
    h.active = [list("q", "Other one")];
    const { container } = mount();
    const titles = [...container.querySelectorAll(".kb-list-card__title")].map((n) => n.textContent);
    expect(titles).toEqual(["Pinned one", "Other one"]);
    expect(screen.queryByRole("heading", { name: "Pinned" })).toBeNull();
    expect(screen.queryByRole("heading", { name: "Lists" })).toBeNull();
  });

  it("opens the form for a new list only when asked", () => {
    mount();
    expect(screen.queryByLabelText("new list title")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "New list" }));
    expect(screen.getByLabelText("new list title")).toBeTruthy();
  });

  it("leads back to the Library, and on to Notes", () => {
    mount();
    expect(screen.getByRole("link", { name: "Library" }).getAttribute("href")).toBe("/?kb=docs");
    expect(screen.getByRole("link", { name: "Notes" }).getAttribute("href")).toBe("/notes?kb=docs");
  });
});
