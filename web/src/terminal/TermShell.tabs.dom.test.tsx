// @vitest-environment jsdom
//
// TOUCHUP1: the rail tab strip's accessible names carry the count on every
// tab that has one, and the count sits on the tab itself, selected or not.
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
    registerRailTab({ id: "knowledge", label: "Knowledge", useBadge: () => 1, node: <div /> });
    registerRailTab({ id: "files", label: "Files", badge: 2, node: <div /> });
    render(shell());
    // Unselected first.
    expect(screen.getByTestId("term-tab-knowledge").getAttribute("aria-label")).toBe("Knowledge, 1 pending");
    expect(screen.getByTestId("term-tab-files").getAttribute("aria-label")).toBe("Files, 2 pending");
    expect(screen.getByRole("tab", { name: "Knowledge, 1 pending" })).toBeTruthy();
    expect(screen.getByTestId("term-tab-changes").getAttribute("aria-label")).toBe("Changes");
    // Then selected.
    fireEvent.click(screen.getByTestId("term-tab-knowledge"));
    expect(screen.getByTestId("term-tab-knowledge").getAttribute("aria-label")).toBe("Knowledge, 1 pending");
    fireEvent.click(screen.getByTestId("term-tab-changes"));
    expect(screen.getByTestId("term-tab-changes").getAttribute("aria-label")).toBeNull();
  });

  it("the count is the tab's own, outside the glyph and the name, selected or not", () => {
    registerRailTab({ id: "knowledge", label: "Knowledge", useBadge: () => 1, node: <div /> });
    render(shell());
    const tab = screen.getByTestId("term-tab-knowledge");
    expect(tab.querySelector(".kb-panel__tab-icon .kb-panel__badge")).not.toBeNull();
    fireEvent.click(tab);
    const label = tab.querySelector(".kb-panel__tab-label") as HTMLElement;
    const badge = tab.querySelector(".kb-panel__badge") as HTMLElement;
    expect(badge.closest(".kb-panel__tab-icon")).toBeNull();
    expect(badge.classList.contains("kb-panel__badge--inline")).toBe(true);
    expect(label.nextElementSibling).toBe(badge);
    expect(badge.getAttribute("aria-label")).toBe("1 pending");
    expect(badge.getAttribute("data-tone")).toBe("warn");
  });

  it("a count of what runs is named 'N running' and takes the working tone, on the strip and on the mini strip", () => {
    registerRailTab({ id: "agents", label: "Agents", useBadge: () => 3, badgeKind: "running", node: <div /> });
    render(shell());
    const agents = screen.getByRole("tab", { name: "Agents, 3 running" });
    const badge = agents.querySelector(".kb-panel__badge") as HTMLElement;
    expect(badge.getAttribute("data-tone")).toBe("ok");
    expect(badge.getAttribute("aria-label")).toBe("3 running");
    fireEvent.click(screen.getByTestId("term-rail-shrink"));
    expect(screen.getByRole("button", { name: "Open Agents, 3 running" })).toBe(screen.getByTestId("mini-tab-agents"));
    expect(screen.getByTestId("mini-badge-agents").getAttribute("data-tone")).toBe("ok");
  });

  it("the mini strip names each tab 'Open Label' with the same count, and the tab it opens carries that count", () => {
    registerRailTab({ id: "knowledge", label: "Knowledge", useBadge: () => 1, node: <div /> });
    registerRailTab({ id: "files", label: "Files", badge: 2, node: <div /> });
    render(shell());
    // The shrink control is never one of the tabs: the strip's names are unchanged with it present.
    expect(screen.getAllByRole("tab")).toHaveLength(6);
    fireEvent.click(screen.getByTestId("term-rail-shrink"));
    expect(screen.queryByRole("tab")).toBeNull();
    expect(screen.getByRole("button", { name: "Open Knowledge, 1 pending" })).toBe(screen.getByTestId("mini-tab-knowledge"));
    expect(screen.getByRole("button", { name: "Open Files, 2 pending" })).toBe(screen.getByTestId("mini-tab-files"));
    expect(screen.getByTestId("mini-tab-changes").getAttribute("aria-label")).toBe("Open Changes");
    fireEvent.click(screen.getByTestId("mini-tab-files"));
    const files = screen.getByTestId("term-tab-files");
    expect(files.getAttribute("aria-selected")).toBe("true");
    expect(files.getAttribute("aria-label")).toBe("Files, 2 pending");
    expect(files.querySelector(".kb-panel__badge--inline")?.textContent).toBe("2");
  });
});
