// @vitest-environment jsdom
//
// Where a document is filed: one line of links. The rest is in the rows of Details, without the empty ones.
import { afterEach, describe, expect, it } from "vitest";
import { cleanup, render } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import type { DocSummary } from "../../api/client";
import type { ReadingSummary } from "../../api/reading";
import Passport, { DocFacts } from "./Passport";

afterEach(cleanup);

const doc = {
  id: "c765f4e41d6c0000",
  title: "T",
  source_relative: "notes/a-file.html",
  folder: "notes",
  kb_category: "design",
  mtime_unix: 1_790_000_000,
  created_unix: 1_780_000_000,
  indexed_at_unix: 1_790_000_100,
  word_count: 5000,
  svg_count: 2,
  table_count: 0,
  code_block_count: 1,
} as unknown as DocSummary;

describe("Passport", () => {
  it("is one line: folder, category and last change, each a link into the Library", () => {
    const { container } = render(
      <MemoryRouter>
        <Passport kb="k" doc={doc} categoryCount={7} />
      </MemoryRouter>,
    );
    const lines = container.querySelectorAll(".kb-pinsp__passport-line");
    expect(lines).toHaveLength(1);
    const text = lines[0]!.textContent!;
    for (const w of ["notes", "design", "changed"]) expect(text).toContain(w);
    expect(text).not.toContain("c765f4e41d6c");
    expect(container.querySelector('a[href*="category=design"]')!.getAttribute("title")).toBe("all design documents (7)");
  });
});

describe("DocFacts", () => {
  const names = (c: HTMLElement) => [...c.querySelectorAll("dt")].map((d) => d.textContent);

  it("lists what the document has, and leaves out what it has none of", () => {
    const { container } = render(<DocFacts doc={doc} />);
    expect(names(container)).toEqual(["File", "Id", "Created", "Indexed", "Words", "Drawings", "Code blocks"]);
    expect(container.textContent).toContain("a-file.html");
    expect(container.textContent).toContain("c765f4e41d6c");
  });

  it("holds the numbers of the reading that the sentence leaves out", () => {
    const seen = { read_pct: 55, active_ms_total: 75_000, visit_count: 2 } as unknown as ReadingSummary;
    const { container } = render(<DocFacts doc={doc} summary={seen} />);
    expect(names(container).slice(-3)).toEqual(["Read at reading pace", "Active time", "Visits"]);
    expect(container.textContent).toContain("1m 15s");
  });
});
