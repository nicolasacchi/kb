// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";
import { renderToString } from "react-dom/server";
import SearchViewBar, { PHONE_MAX_VISIBLE } from "./SearchViewBar";
import { buildSearchClusters, NO_MODEL_REASON, type SearchControlsArgs } from "../../lib/searchControls";

const base: SearchControlsArgs = {
  mode: "hybrid",
  scope: "one",
  limit: 50,
  sort: "relevance",
  noModel: false,
  onMode: () => {},
  onScope: () => {},
  onLimit: () => {},
  onSort: () => {},
};
const render = (noModel: boolean, lead?: ReactNode, over: Partial<SearchControlsArgs> = {}) =>
  renderToString(
    <SearchViewBar
      clusters={buildSearchClusters({ ...base, noModel, ...over })}
      noModel={noModel}
      lead={lead}
      renderSort={() => <select aria-label="sort" className="sort-control__select" />}
    />,
  );

describe("SearchViewBar", () => {
  it("has no title legend and no inner duplicate label; the toolbar keeps its aria-label", () => {
    const html = render(false);
    expect(html).toContain('aria-label="Search view"');
    expect(html).not.toContain("kb-viewbar__title");
    expect(html).not.toContain("kb-viewbar__field-label");
    expect(html).toContain('aria-label="Results"');
    // DKLIBB: on a desktop the legends stay for assistive tech (visually hidden), never painted.
    const legends = [...html.matchAll(/kb-viewbar__legend kb-viewbar__sr">([^<]+)</g)].map((m) => m[1]);
    expect(legends).toEqual(["Mode", "Scope", "Results", "Sort"]);
    expect(html).not.toContain("kb-search__viewbar-note");
  });

  it("puts the no-model caption in ONE line under the bar, not between the buttons", () => {
    const root = document.createElement("div");
    root.innerHTML = render(true);
    const toolbar = root.querySelector("[data-kb-viewbar]")!;
    const notes = root.querySelectorAll(".kb-search__viewbar-note");
    expect(notes.length).toBe(1);
    expect(notes[0].textContent).toBe(NO_MODEL_REASON);
    // after the toolbar in document order, and not inside it
    expect(toolbar.contains(notes[0])).toBe(false);
    expect(toolbar.compareDocumentPosition(notes[0]) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    // no caption element between the segment buttons; the disabled group carries the title
    expect(toolbar.querySelector(".kb-viewbar__reason")).toBeNull();
    expect(root.querySelector(`[title="${NO_MODEL_REASON}"] [data-kb-viewbar-control="mode-model"]`)).not.toBeNull();
  });

  describe("on a phone (PHUI2 LIB)", () => {
    const phone = (on: boolean) =>
      vi.stubGlobal("matchMedia", (q: string) => ({
        matches: on,
        media: q,
        addEventListener: () => {},
        removeEventListener: () => {},
      }));
    afterEach(() => vi.unstubAllGlobals());

    it("shows one control (Mode) and folds Scope, Results and Sort behind More; the count rides the lead", () => {
      phone(true);
      expect(PHONE_MAX_VISIBLE).toBe(1);
      const html = render(false, <span className="kb-search__meta">12 results</span>);
      const legends = [...html.matchAll(/kb-viewbar__legend[^"]*">([^<]+)</g)].map((m) => m[1]);
      expect(legends).toEqual(["Mode"]);
      expect(html).toContain("data-kb-viewbar-more");
      expect(html).toContain('aria-haspopup="dialog"');
      expect(html.indexOf("12 results")).toBeGreaterThan(-1);
      expect(html.indexOf("12 results")).toBeLessThan(html.indexOf("data-kb-viewbar-cluster"));
    });

    it("desktop keeps all four clusters and no More; the meta line rides the lead, once", () => {
      phone(false);
      const html = render(false, <span className="kb-search__meta">12 results</span>);
      expect(html).not.toContain("data-kb-viewbar-more");
      expect(html).toContain('aria-label="Results"');
      expect(html.match(/kb-search__meta/g)?.length).toBe(1);
      expect(html.indexOf("12 results")).toBeLessThan(html.indexOf("data-kb-viewbar-cluster"));
      expect(html).not.toContain("kb-viewbar__legend\">");
    });

    it("a words sort gets a direction row only when the phone asks for one", () => {
      const ids = (over: Partial<SearchControlsArgs>) =>
        buildSearchClusters({ ...base, ...over })
          .flatMap((c) => c.controls)
          .map((c) => c.id);
      expect(ids({ sort: "words" })).not.toContain("sort-dir");
      const toggle = { dir: "desc" as const, onToggle: () => {} };
      expect(ids({ sort: "words", dirToggle: toggle })).toContain("sort-dir");
      expect(ids({ sort: "relevance", dirToggle: toggle })).not.toContain("sort-dir");
    });
  });
});
