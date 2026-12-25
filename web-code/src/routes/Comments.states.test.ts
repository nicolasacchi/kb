import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter, Route, Routes } from "react-router";
import { beforeEach, describe, expect, it, vi } from "vitest";

interface Q {
  data?: unknown;
  isLoading: boolean;
  error: Error | null;
  refetch: () => void;
}
const h = vi.hoisted(() => ({ lanes: {} as Record<string, unknown>, summary: {} as unknown }));
vi.mock("../hooks/useComments", () => ({
  useComments: (p?: { state?: string }) => h.lanes[p?.state ?? ""] ?? { isLoading: false, error: null },
  useCommentsSummary: () => h.summary,
}));

import Comments from "./Comments";

const q = (over: Partial<Q>): Q => ({ isLoading: false, error: null, refetch: () => undefined, ...over });
const none = q({ data: { comments: [], total: 0, truncated: false } });
const one = (state: string) =>
  q({
    data: {
      comments: [
        {
          path: `${state}.rs`,
          line_start: 3,
          kind: "doc",
          keyword: null,
          text: "words",
          state: { state, age_days: 2, code_commit: "aaaaaaaaaa", doc_commit: "bbbbbbbbbb" },
        },
      ],
      total: 1,
      truncated: false,
    },
  });

function render(): string {
  return renderToStaticMarkup(
    createElement(
      MemoryRouter,
      { initialEntries: ["/r/demo/~comments"] },
      createElement(Routes, null, createElement(Route, { path: "/r/:repo/~comments", element: createElement(Comments) })),
    ),
  );
}
const sections = (html: string) => [...html.matchAll(/data-kbc-comments-dash-section="([a-z]+)"/g)].map((m) => m[1]);

describe("Comments sections", () => {
  beforeEach(() => {
    h.summary = q({ data: { total: 2, by_kind: {}, by_keyword: {}, state_basis: { excluded_reason: "" } } });
    h.lanes = { drifted: none, aged: none, unreasoned: none };
  });

  it("a section that failed never reads as one with nothing in it", () => {
    h.lanes = { ...h.lanes, drifted: q({ error: new Error("blame timed out") }) };
    const out = render();
    expect(out).toContain("blame timed out");
    expect(out).not.toContain("Nothing needs a look");
  });

  it("says that nothing needs a look only when every section answered empty", () => {
    expect(render()).toContain("Nothing needs a look");
  });

  it("a slow first section holds back the ones under it", () => {
    h.lanes = { drifted: q({ isLoading: true }), aged: one("aged"), unreasoned: one("unreasoned") };
    expect(sections(render())).toEqual([]);
    h.lanes = { ...h.lanes, drifted: one("drifted") };
    expect(sections(render())).toEqual(["drifted", "aged", "unreasoned"]);
  });
});
