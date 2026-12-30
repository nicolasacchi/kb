// @vitest-environment jsdom
// What the Filter button of Search holds. Each choice is one change of the address.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";

const m = vi.hoisted(() => ({ sessions: vi.fn() }));
vi.mock("../../hooks/useTags", () => ({ useTagsState: () => ({ tags: [{ name: "pm", count: 3, color_seed: 1 }], loading: false }) }));
vi.mock("../library/FilterPanel", async (original) => ({
  ...(await original<typeof import("../library/FilterPanel")>()),
  FolderChoice: () => <p>the folders</p>,
}));
vi.mock("./rail/ListPicker", () => ({ default: () => <p>the lists</p> }));
vi.mock("./rail/SessionPicker", () => ({
  default: () => {
    m.sessions();
    return <p>the sessions</p>;
  },
}));

import SearchFilter, { type SearchFilterProps } from "./SearchFilter";

const set = vi.fn();
const setMany = vi.fn();
const show = (address = "", over: Partial<SearchFilterProps> = {}) =>
  render(
    <SearchFilter kb="notes" params={new URLSearchParams(address)} mode="hybrid" noModel={false} sort="relevance" set={set} setMany={setMany} {...over} />,
  );
const press = (name: string | RegExp) => fireEvent.click(screen.getByRole("button", { name }));
/** Every section open, whatever this browser remembers. */
const openAll = () => {
  for (let i = 0; i < 3; i++) {
    for (const b of screen.queryAllByRole("button", { expanded: false })) fireEvent.click(b);
  }
};

beforeEach(() => {
  localStorage.clear();
  set.mockClear();
  setMany.mockClear();
  m.sessions.mockClear();
});
afterEach(cleanup);

describe("SearchFilter", () => {
  it("reading and date, in plain words, write the words of the server", () => {
    show();
    press("Not read");
    expect(set).toHaveBeenLastCalledWith("read", "unread");
    press("Last week");
    expect(setMany).toHaveBeenLastCalledWith({ since: "week" });
    press("Any time");
    expect(setMany).toHaveBeenLastCalledWith({ since: null, since_field: null });
  });

  it("a tag goes round: these, not these, no matter", () => {
    show();
    openAll();
    press(/pm/);
    expect(setMany).toHaveBeenLastCalledWith({ tags: "pm", exclude_tags: null });
    cleanup();
    show("tags=pm");
    openAll();
    press(/pm/);
    expect(setMany).toHaveBeenLastCalledWith({ tags: null, exclude_tags: "pm" });
    cleanup();
    show("exclude_tags=pm");
    openAll();
    press(/pm/);
    expect(setMany).toHaveBeenLastCalledWith({ tags: null, exclude_tags: null });
  });

  it("the order and the way of searching are under More filters, the usual one written as nothing", () => {
    show("", { sort: "title", mode: "keyword" });
    openAll();
    press("Last opened");
    expect(setMany).toHaveBeenLastCalledWith({ sort: "opened", dir: null });
    press("Best match");
    expect(setMany).toHaveBeenLastCalledWith({ sort: null, dir: null });
    press("Meaning only");
    expect(set).toHaveBeenLastCalledWith("mode", "semantic");
    press("Words and meaning");
    expect(set).toHaveBeenLastCalledWith("mode", null);
  });

  it("an order can be turned round; the usual order cannot", () => {
    show("", { sort: "modified" });
    openAll();
    fireEvent.click(screen.getByRole("checkbox", { name: "The other way round" }));
    expect(set).toHaveBeenLastCalledWith("dir", "asc");
    cleanup();
    show("dir=asc", { sort: "modified" });
    openAll();
    fireEvent.click(screen.getByRole("checkbox", { name: "The other way round" }));
    expect(set).toHaveBeenLastCalledWith("dir", null);
    cleanup();
    show();
    openAll();
    expect(screen.queryByRole("checkbox", { name: "The other way round" })).toBeNull();
  });

  it("without a model there is no choice of the way, and it says why", () => {
    show("", { noModel: true });
    openAll();
    expect(screen.queryByRole("button", { name: "Meaning only" })).toBeNull();
    expect(screen.getByText(/has no model for the meaning/)).toBeTruthy();
  });

  it("the long list of sessions is read only when it is asked for", () => {
    show();
    openAll();
    expect(m.sessions).not.toHaveBeenCalled();
    press("Choose a session");
    expect(m.sessions).toHaveBeenCalled();
    cleanup();
    m.sessions.mockClear();
    show("session=s1");
    openAll();
    expect(m.sessions).toHaveBeenCalled();
  });

  it("an exact value is applied with Enter, not at every letter", () => {
    show();
    openAll();
    const field = screen.getByRole("textbox", { name: "Category, exact value" });
    fireEvent.change(field, { target: { value: "note" } });
    expect(set).not.toHaveBeenCalled();
    fireEvent.keyDown(field, { key: "Enter" });
    expect(set).toHaveBeenCalledWith("category", "note");
  });

  it("a search in no one corpus has no folders, tags, lists or sessions to choose", () => {
    show("", { kb: undefined });
    openAll();
    for (const t of ["the folders", "the lists", "pm", "Choose a session"]) expect(screen.queryByText(t)).toBeNull();
  });
});
