// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter, useLocation } from "react-router-dom";
import ActiveFilters, { activeFilters } from "./ActiveFilters";

afterEach(cleanup);
const NOW = new Date(2026, 11, 28, 12).getTime();
const Where = () => <p data-testid="where">{useLocation().search}</p>;
const mount = (url: string, warnings: string[] = []) =>
  render(
    <MemoryRouter initialEntries={[url]}>
      <ActiveFilters nowMs={NOW} warnings={warnings} />
      <Where />
    </MemoryRouter>,
  );
const at = () => new URLSearchParams(screen.getByTestId("where").textContent ?? "");

describe("the filters in force", () => {
  it("names every filter an address can carry, so none works unseen", () => {
    const names = (q: string) => activeFilters(new URLSearchParams(q), NOW).map((f) => f.label);
    expect(names("tags=a,draft")).toEqual(["Tag: a", "Drafts"]);
    expect(names("caps=svg")).toEqual(["Contains drawings"]);
    expect(names("category=note")).toEqual(["Category: note"]);
    expect(names("read=never-opened")).toEqual(["Not opened"]);
    expect(names("since=7d")).toEqual(["Last 7 days"]);
    expect(names("since=all")).toEqual([]);
    expect(names("index=1")).toEqual(["Index pages only"]);
    expect(names("ids=a,b")).toEqual(["2 chosen documents"]);
    expect(names("q=status:open")).toEqual(["status:open"]);
    expect(names(`from=${NOW / 1000 - 86_400}&to=${NOW / 1000}`)).toEqual(["Changed yesterday to today"]);
    // The path above the list names the folder.
    expect(names("folder=plans")).toEqual([]);
  });

  it("one press takes one away and leaves the others", () => {
    mount("/?kb=canon&tags=a,b&since=7d");
    fireEvent.click(screen.getByRole("button", { name: "Remove filter: Tag: a" }));
    expect(at().get("tags")).toBe("b");
    expect(at().get("since")).toBe("7d");
  });

  it("Clear filter keeps the corpus, the folder and the view, and then nothing is left to clear", () => {
    mount("/?kb=canon&folder=plans&view=grid&tags=a&read=read", ["unknown word: x"]);
    expect(screen.getByRole("status").textContent).toBe("unknown word: x");
    fireEvent.click(screen.getByRole("button", { name: "Clear filter" }));
    expect(Object.fromEntries(at())).toEqual({ kb: "canon", folder: "plans", view: "grid" });
    expect(screen.queryByRole("button", { name: "Clear filter" })).toBeNull();
  });
});
