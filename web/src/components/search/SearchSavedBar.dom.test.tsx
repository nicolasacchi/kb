// @vitest-environment jsdom
//
// DKLIBB - the desktop Saved and Recent controls: two icon buttons with count badges over one popover, the
// name of a saved search asked INLINE (Enter saves, Esc cancels, no browser prompt), and no `window.prompt`
// anywhere in the files this unit owns.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import SearchSavedBar from "./SearchSavedBar";

const h = vi.hoisted(() => ({
  phone: false,
  save: vi.fn(() => true),
  remove: vi.fn(),
  queries: [{ name: "canon notes", path: "/search", search: "?q=canon", saved_at: 1 }] as Array<{
    name: string;
    path: string;
    search: string;
    saved_at: number;
  }>,
  recents: [
    { q: "alpha", hits: 3, mode: "hybrid" },
    { q: "beta", hits: 0, mode: "keyword" },
  ] as Array<{ q: string; hits: number; mode: string }>,
}));

vi.mock("../../hooks/useIsMobile", () => ({ useIsMobile: () => h.phone }));
vi.mock("../../hooks/useSavedQueries", () => ({
  useSavedQueries: () => ({ queries: h.queries, save: h.save, remove: h.remove, matchesCurrent: () => undefined }),
}));
vi.mock("../../hooks/useRecentQueries", () => ({ useRecentQueries: () => h.recents }));

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as {
  readFileSync(path: string, enc: "utf8"): string;
};

const mount = (onApplyQuery = vi.fn()) =>
  render(
    <MemoryRouter initialEntries={["/search?kb=canon&q=canon"]}>
      <SearchSavedBar kb="canon" onApplyQuery={onApplyQuery} />
    </MemoryRouter>,
  );

afterEach(() => {
  cleanup();
  h.phone = false;
  h.save.mockClear();
  h.remove.mockClear();
});

describe("SearchSavedBar on a desktop", () => {
  it("is two icon buttons with count badges; the old words stay in the DOM on the Saved one", () => {
    const { container } = mount();
    const saved = screen.getByRole("button", { name: "Saved searches" });
    const recent = screen.getByRole("button", { name: "Recent searches" });
    expect(saved.className).toContain("kb-search-saved__btn");
    expect(recent.className).not.toContain("kb-search-saved__btn");
    expect(container.querySelectorAll(".kb-search-saved__btn").length).toBe(1);
    expect(saved.textContent).toContain("Saved · Recent");
    expect(saved.querySelector(".kb-search-saved__badge")?.textContent).toBe("1");
    expect(recent.querySelector(".kb-search-saved__badge")?.textContent).toBe("2");
    expect(saved.getAttribute("aria-expanded")).toBe("false");
  });

  it("each button opens its own section; the open button reports aria-expanded and aria-controls", () => {
    mount();
    const saved = screen.getByRole("button", { name: "Saved searches" });
    const recent = screen.getByRole("button", { name: "Recent searches" });
    fireEvent.click(recent);
    expect(recent.getAttribute("aria-expanded")).toBe("true");
    expect(saved.getAttribute("aria-expanded")).toBe("false");
    expect(document.getElementById(recent.getAttribute("aria-controls")!)).not.toBeNull();
    expect(screen.getByText("alpha")).toBeTruthy();
    expect(screen.queryByText("canon notes")).toBeNull();
    fireEvent.click(saved);
    expect(screen.getByText("canon notes")).toBeTruthy();
    expect(screen.queryByText("alpha")).toBeNull();
    fireEvent.click(saved);
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("a recent row re-applies its query and mode", () => {
    const apply = vi.fn();
    mount(apply);
    fireEvent.click(screen.getByRole("button", { name: "Recent searches" }));
    fireEvent.click(screen.getByText("beta"));
    expect(apply).toHaveBeenCalledWith("beta", "keyword");
  });

  it("+ save current asks for the name INLINE: Enter saves, no window.prompt", () => {
    const prompt = vi.spyOn(window, "prompt").mockReturnValue("nope");
    mount();
    fireEvent.click(screen.getByRole("button", { name: "Saved searches" }));
    fireEvent.click(screen.getByRole("button", { name: "+ save current" }));
    const input = screen.getByRole("textbox", { name: "Save this search as" });
    fireEvent.change(input, { target: { value: "mine" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(h.save).toHaveBeenCalledWith("mine");
    expect(screen.queryByRole("textbox", { name: "Save this search as" })).toBeNull();
    expect(prompt).not.toHaveBeenCalled();
    prompt.mockRestore();
  });

  it("Esc cancels the inline name without saving, and an empty name never saves", () => {
    const prompt = vi.spyOn(window, "prompt");
    mount();
    fireEvent.click(screen.getByRole("button", { name: "Saved searches" }));
    fireEvent.click(screen.getByRole("button", { name: "+ save current" }));
    const input = screen.getByRole("textbox", { name: "Save this search as" });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(h.save).not.toHaveBeenCalled();
    fireEvent.change(input, { target: { value: "x" } });
    fireEvent.keyDown(input, { key: "Escape" });
    expect(h.save).not.toHaveBeenCalled();
    expect(screen.queryByRole("textbox", { name: "Save this search as" })).toBeNull();
    expect(prompt).not.toHaveBeenCalled();
    prompt.mockRestore();
  });
});

describe("SearchSavedBar on a phone", () => {
  it("keeps the one Bookmark button and its name", () => {
    h.phone = true;
    mount();
    const btn = screen.getByRole("button", { name: "saved and recent searches" });
    expect(btn.className).toBe("kb-search-saved__btn");
    expect(screen.queryByRole("button", { name: "Recent searches" })).toBeNull();
  });
});

describe("no window.prompt in the Search page files (DKLIBB)", () => {
  it.each([
    "src/routes/search.tsx",
    "src/components/search/SearchSavedBar.tsx",
    "src/components/search/SearchViewBar.tsx",
    "src/components/search/SearchRail.tsx",
    "src/components/search/SearchChipBar.tsx",
    "src/components/search/ZeroHitRecovery.tsx",
    "src/lib/searchControls.ts",
  ])("%s", (file) => {
    expect(fs.readFileSync(file, "utf8")).not.toMatch(/window\.prompt|\bprompt\(/);
  });
});
