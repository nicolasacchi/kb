import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it } from "vitest";
import type { LaneSection } from "../../api/types";
import SearchSection from "./SearchSection";

function render(section: LaneSection, emptyNote?: string): string {
  return renderToStaticMarkup(
    createElement(
      MemoryRouter,
      null,
      createElement(SearchSection, {
        section,
        laneIndex: 0,
        sections: [section],
        cursor: { section: 0, row: -1 },
        query: "",
        emptyNote,
        onHover: () => undefined,
        onPopover: () => undefined,
      }),
    ),
  );
}
const files = (results: unknown[]): LaneSection => ({ lane: "files", results, truncated: false });

describe("SearchSection files rows", () => {
  it("a recent file says when it was opened, and never prints the raw time", () => {
    const openedAt = Date.now() - 2 * 60 * 60_000;
    const out = render(files([{ repo: "demo", path: "src/a.rs", score: openedAt }]));
    expect(out).toContain("opened 2 hours ago");
    expect(out).not.toContain(String(openedAt));
  });

  it("a match prints no ranking number", () => {
    const out = render(files([{ repo: "demo", path: "src/a.rs", score: 149, tier: "fuzzy" }]));
    expect(out).toContain("src/a.rs");
    expect(out).not.toContain("149");
  });

  it("an empty lane says the caller's words, else that nothing matched", () => {
    expect(render(files([]), "No file opened yet.")).toContain("No file opened yet.");
    expect(render(files([]))).toContain("No matches");
  });
});
