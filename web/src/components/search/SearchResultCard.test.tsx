import { describe, expect, it } from "vitest";
import { renderToString } from "react-dom/server";
import { MemoryRouter } from "react-router-dom";
import type { SearchHit } from "../../api/client";
import SearchResultCard, { type SearchResultCardProps } from "./SearchResultCard";

const NOW = Date.UTC(2026, 11, 30, 12);
const hit = (more: object = {}): SearchHit =>
  ({
    id: "a",
    title: "The backup plan",
    source_relative: "home/server/plan.html",
    kb: "alpha",
    tags: [],
    score: 0.5,
    snippet: "every week the BACKUP goes to the second disk",
    ...more,
  }) as unknown as SearchHit;
const html = (h: SearchHit, more: Partial<SearchResultCardProps> = {}) =>
  renderToString(
    <MemoryRouter>
      <SearchResultCard hit={h} kb="alpha" query="backup" nowMs={NOW} {...more} />
    </MemoryRouter>,
  );

describe("SearchResultCard", () => {
  it("is one real link, with the words marked in the title and in the sentence", () => {
    const s = html(hit());
    expect(s.match(/<a /g)).toHaveLength(1);
    expect(s).toContain('href="/a/alpha/home/server/plan.html"');
    expect(s).toContain('<mark class="kb-hl">backup</mark>');
    expect(s).toContain('<mark class="kb-hl">BACKUP</mark>');
  });

  it("says where it lies, and no score, tag count or time of the search", () => {
    const s = html(hit());
    expect(s).toContain("home/server");
    expect(s).not.toContain("score");
    expect(s).not.toContain("0.5");
  });

  it("names the corpus only where the list holds more than one", () => {
    expect(html(hit())).not.toContain("<span>alpha</span>");
    expect(html(hit(), { showCorpus: true })).toContain("<span>alpha</span>");
  });

  it("found by its meaning alone it shows the document's own summary", () => {
    expect(html(hit({ snippet: undefined, summary: "How the server is saved." }))).toContain("How the server is saved.");
  });

  it("where a group shows only a few, the sentence is left out", () => {
    expect(html(hit(), { brief: true })).not.toContain("second disk");
  });
});
