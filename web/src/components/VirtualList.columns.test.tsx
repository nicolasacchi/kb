// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import VirtualList from "./VirtualList";
import type { DocSummary } from "../api/client";

// DK-LIB-A: the Index's Columns chooser is the shared `Menu` (an icon trigger, arrow keys, Esc returns focus),
// one checkbox-role item per column, and the sort marker is an icon, not a glyph.
beforeEach(() => {
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
  vi.stubGlobal("matchMedia", (q: string) => ({
    matches: false,
    media: q,
    onchange: null,
    addEventListener: () => {},
    removeEventListener: () => {},
    addListener: () => {},
    removeListener: () => {},
    dispatchEvent: () => false,
  }));
  localStorage.clear();
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const docs = [{ id: "abc123def456", title: "A", source_relative: "a.html", path: "/abs/a.html", folder: "" }] as unknown as DocSummary[];

function mount(url = "/?view=list") {
  return render(
    <QueryClientProvider client={new QueryClient()}>
      <MemoryRouter initialEntries={[url]}>
        <VirtualList docs={docs} kb="k" />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

describe("Index Columns menu", () => {
  it("is an icon trigger on the shared Menu, closed until opened", () => {
    const c = mount();
    const trigger = screen.getByTestId("index-columns");
    expect(trigger.getAttribute("aria-label")).toBe("Columns");
    expect(trigger.getAttribute("aria-haspopup")).toBe("menu");
    expect(trigger.getAttribute("aria-expanded")).toBe("false");
    expect(trigger.querySelector("svg")).not.toBeNull();
    expect(c.container.querySelector('[role="menu"]')).toBeNull();
  });

  it("lists every column as a checkbox item (ids kept), Title locked, and a pick toggles it and persists", () => {
    mount();
    fireEvent.click(screen.getByTestId("index-columns"));
    const menu = screen.getByRole("menu", { name: "Columns" });
    expect(menu.className).toContain("list-head__menu");
    const cat = screen.getByTestId("index-col-category");
    expect(cat.getAttribute("role")).toBe("menuitemcheckbox");
    expect(cat.getAttribute("aria-checked")).toBe("false");
    expect((screen.getByTestId("index-col-title") as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(cat);
    // the choice persisted per kb and the header grew the column
    expect(localStorage.getItem("kb:list-columns:k")).toContain("category");
    expect(document.querySelector('[data-testid="index-head"] [data-col="category"]')).not.toBeNull();
    // the Menu closed on the pick and handed focus back to the trigger
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(screen.getByTestId("index-columns"));
  });

  it("Escape closes the menu and returns focus to the trigger", () => {
    mount();
    const trigger = screen.getByTestId("index-columns");
    fireEvent.click(trigger);
    expect(screen.getByRole("menu")).not.toBeNull();
    fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(trigger);
  });

  it("the active sort header draws an arrow icon, not a text glyph", () => {
    mount("/?view=list&sort=words&dir=asc");
    const mark = document.querySelector(".list-head__dir")!;
    expect(mark.querySelector("svg")).not.toBeNull();
    expect(mark.textContent).toBe("");
  });
});
