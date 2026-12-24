// @vitest-environment jsdom
//
// TOUCHUP1: the rail tab strip's accessible names carry the pending count on every
// tab that has one, and the selected tab's badge sits in flow after its label.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { TermShell } from "./TermShell";
vi.mock("@kb/ui/useCloseRequest", () => ({ useCloseRequest: vi.fn() }));
vi.mock("./rail/registerTabs", () => ({}));
vi.mock("./needs/NeedsYouBanner", () => ({ NeedsYouBanner: () => null }));
// The mini strip's own facts (a query consumer) are pinned in rail/mini; here only its tab names and counts.
vi.mock("./hub/useSwitchRows", () => ({ useSwitchRows: () => [] }));
import { registerRailTab, resetRailTabs } from "./rail/registry";

// Wide enough that the rail is shown open.
beforeEach(() => {
  vi.stubGlobal("innerWidth", 1920);
});
afterEach(() => {
  cleanup();
  resetRailTabs();
  vi.unstubAllGlobals();
  window.localStorage.clear();
});

function shell() {
  vi.stubGlobal(
    "matchMedia",
    (q: string) => ({ matches: false, media: q, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} }) as unknown as MediaQueryList,
  );
  return (
    <TermShell termId="t1" harness="claude">
      <div />
    </TermShell>
  );
}

describe("rail tab names and badges", () => {
  it("a tab with a count is named 'Label, N pending', selected or not; a tab without keeps its name", () => {
    registerRailTab({ id: "board", label: "Board", useBadge: () => 1, node: <div /> });
    registerRailTab({ id: "files", label: "Files", badge: 2, node: <div /> });
    render(shell());
    // Unselected first.
    expect(screen.getByTestId("term-tab-board").getAttribute("aria-label")).toBe("Board, 1 pending");
    expect(screen.getByTestId("term-tab-files").getAttribute("aria-label")).toBe("Files, 2 pending");
    expect(screen.getByRole("tab", { name: "Board, 1 pending" })).toBeTruthy();
    expect(screen.getByTestId("term-tab-changes").getAttribute("aria-label")).toBe("Changes");
    // Then selected.
    fireEvent.click(screen.getByTestId("term-tab-board"));
    expect(screen.getByTestId("term-tab-board").getAttribute("aria-label")).toBe("Board, 1 pending");
    fireEvent.click(screen.getByTestId("term-tab-changes"));
    expect(screen.getByTestId("term-tab-changes").getAttribute("aria-label")).toBeNull();
  });

  it("the selected tab's badge follows its label in flow; an unselected tab's badge stays on the icon", () => {
    registerRailTab({ id: "board", label: "Board", useBadge: () => 1, node: <div /> });
    render(shell());
    const board = screen.getByTestId("term-tab-board");
    expect(board.querySelector(".kb-termshell__tab-icon .kb-termshell__badge")).not.toBeNull();
    fireEvent.click(board);
    const label = board.querySelector(".kb-termshell__tab-label") as HTMLElement;
    const badge = board.querySelector(".kb-termshell__badge") as HTMLElement;
    expect(badge.closest(".kb-termshell__tab-icon")).toBeNull();
    expect(badge.classList.contains("kb-termshell__badge--inline")).toBe(true);
    expect(label.nextElementSibling).toBe(badge);
    expect(badge.getAttribute("aria-label")).toBe("1 pending");
  });

  it("the mini strip names each tab 'Open Label' with the same count, and the tab it opens carries that count", () => {
    registerRailTab({ id: "board", label: "Board", useBadge: () => 1, node: <div /> });
    registerRailTab({ id: "files", label: "Files", badge: 2, node: <div /> });
    render(shell());
    // The shrink control is never one of the tabs: the strip's names are unchanged with it present.
    expect(screen.getAllByRole("tab")).toHaveLength(7);
    fireEvent.click(screen.getByTestId("term-rail-shrink"));
    expect(screen.queryByRole("tab")).toBeNull();
    expect(screen.getByRole("button", { name: "Open Board, 1 pending" })).toBe(screen.getByTestId("mini-tab-board"));
    expect(screen.getByRole("button", { name: "Open Files, 2 pending" })).toBe(screen.getByTestId("mini-tab-files"));
    expect(screen.getByTestId("mini-tab-changes").getAttribute("aria-label")).toBe("Open Changes");
    fireEvent.click(screen.getByTestId("mini-tab-files"));
    const files = screen.getByTestId("term-tab-files");
    expect(files.getAttribute("aria-selected")).toBe("true");
    expect(files.getAttribute("aria-label")).toBe("Files, 2 pending");
    expect(files.querySelector(".kb-termshell__badge--inline")?.textContent).toBe("2");
  });
});
