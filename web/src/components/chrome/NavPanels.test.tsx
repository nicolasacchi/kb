// @vitest-environment jsdom
import type { ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { iconGuide } from "@kb/ui/iconGuide";
import { ICON_GUIDE } from "../../terminal/phone/iconGuide";
import { guideEntries, IconGuidePanel, NavPanelHost, SavedQueriesPanel, StatusPanel } from "./NavPanels";

const sq = vi.hoisted(() => ({
  queries: [{ name: "recent notes", path: "/", search: "?since=7d", saved_at: 1 }],
  save: vi.fn(() => true),
  remove: vi.fn(),
}));
vi.mock("../../hooks/useSavedQueries", () => ({
  useSavedQueries: () => ({ queries: sq.queries, save: sq.save, remove: sq.remove, matchesCurrent: () => undefined }),
}));
vi.mock("../DaemonDetail", () => ({ default: () => <div data-testid="daemon-detail">detail</div> }));

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

const wrap = (ui: ReactNode) => render(<MemoryRouter>{ui}</MemoryRouter>);

describe("NavPanels (PH2SHELLA)", () => {
  it("the guide is the shared guide plus the terminal entries appended web-side", () => {
    const e = guideEntries();
    const shared = iconGuide();
    expect(e.slice(0, shared.length)).toEqual(shared);
    const tail = e.slice(shared.length).map((x) => x.name);
    expect(tail).toEqual(ICON_GUIDE.filter((g) => g.icon in Icon).map((g) => g.name));
    expect(tail.length).toBeGreaterThan(0);
  });

  it("the Icon guide panel is a slim sheet listing every entry", () => {
    wrap(<IconGuidePanel onClose={() => {}} />);
    const sheet = document.querySelector("[data-kb-sheet]")!;
    expect(sheet.classList.contains("kb-sheet--slim")).toBe(true);
    expect(screen.getByRole("dialog", { name: "Icon guide" })).toBeTruthy();
    expect(sheet.querySelectorAll(".kb-guide__row").length).toBe(guideEntries().length);
    expect(sheet.textContent).toContain("Saved queries");
    expect(sheet.textContent).toContain("Hide panel");
  });

  it("saved queries: pick navigates and closes, remove removes, save asks for a name inline", () => {
    const onClose = vi.fn();
    wrap(<SavedQueriesPanel onClose={onClose} />);
    fireEvent.click(screen.getByRole("button", { name: "remove recent notes" }));
    expect(sq.remove).toHaveBeenCalledWith("recent notes");
    fireEvent.click(screen.getByTestId("saved-save-current"));
    const input = screen.getByRole("textbox", { name: "Name this query" });
    fireEvent.change(input, { target: { value: "mine" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(sq.save).toHaveBeenCalledWith("mine");
    expect(onClose).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole("button", { name: "recent notes" }));
    expect(onClose).toHaveBeenCalledTimes(2);
  });

  it("the status panel carries DaemonDetail and the identity warnings", () => {
    wrap(<StatusPanel warnings={["suffix drift"]} onClose={() => {}} />);
    expect(screen.getByTestId("daemon-detail")).toBeTruthy();
    expect(screen.getByRole("alert").textContent).toContain("suffix drift");
  });

  it("the host renders nothing for null and exactly one sheet for a panel", () => {
    const { rerender } = wrap(<NavPanelHost panel={null} warnings={[]} onClose={() => {}} />);
    expect(document.querySelector("[data-kb-sheet]")).toBeNull();
    rerender(
      <MemoryRouter>
        <NavPanelHost panel="status" warnings={[]} onClose={() => {}} />
      </MemoryRouter>,
    );
    expect(document.querySelectorAll("[data-kb-sheet]").length).toBe(1);
  });
});
