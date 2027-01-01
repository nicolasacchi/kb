import { afterEach, describe, expect, it } from "vitest";
import { createElement } from "react";
import { RAIL_TAB_ORDER, railTabs, registerRailTab, resetRailTabs, type RailTab } from "./registry";

const IDS = ["now", "conversation", "agents", "changes", "files", "knowledge"];

afterEach(() => resetRailTabs());

describe("rail registry", () => {
  it("ships the six placeholder tabs in the fixed order", () => {
    expect(railTabs().map((t) => t.id)).toEqual(IDS);
    expect(railTabs().map((t) => t.label)).toEqual([
      "Now",
      "Conversation",
      "Agents",
      "Changes",
      "Files",
      "Knowledge",
    ]);
    expect([...RAIL_TAB_ORDER]).toEqual(IDS);
  });

  it("keeps the fixed order whatever the registration order", () => {
    registerRailTab({ id: "knowledge", label: "Facts", node: null });
    registerRailTab({ id: "conversation", label: "Talk", node: null });
    expect(railTabs().map((t) => t.id)).toEqual(IDS);
    expect(railTabs()[1]?.label).toBe("Talk");
  });

  it("a duplicate id replaces the earlier tab", () => {
    registerRailTab({ id: "files", label: "One", node: null });
    registerRailTab({ id: "files", label: "Two", badge: 3, node: createElement("i") });
    const files = railTabs().filter((t) => t.id === "files");
    expect(files).toHaveLength(1);
    expect(files[0]?.label).toBe("Two");
    expect(files[0]?.badge).toBe(3);
  });

  it("every new id accepts a registration", () => {
    for (const id of ["now", "agents", "changes", "knowledge"] as const) {
      registerRailTab({ id, label: id, node: null });
    }
    expect(railTabs().map((t) => t.label)).toEqual(["now", "Conversation", "agents", "changes", "Files", "knowledge"]);
  });

  it("a tab may carry a useBadge hook", () => {
    const hook = () => 2;
    registerRailTab({ id: "now", label: "Now", useBadge: hook, node: null });
    expect(railTabs().find((t) => t.id === "now")?.useBadge).toBe(hook);
  });

  it("an unknown id throws", () => {
    // Board was a tab: what is for the reader stands in Now. Commands too: its list is the command palette's.
    expect(() => registerRailTab({ id: "board", label: "Board", node: null } as unknown as RailTab)).toThrow(/unknown rail tab/);
    expect(() => registerRailTab({ id: "commands", label: "Commands", node: null } as unknown as RailTab)).toThrow(/unknown rail tab/);
    expect(() => registerRailTab({ id: "nope", label: "x", node: null } as unknown as RailTab)).toThrow(/unknown rail tab/);
  });
});
