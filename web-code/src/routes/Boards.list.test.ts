import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter, Route, Routes } from "react-router";
import { beforeEach, describe, expect, it, vi } from "vitest";

const h = vi.hoisted(() => ({ query: {} as Record<string, unknown> }));
vi.mock("../hooks/useBoards", () => ({
  useBoards: (_repo: string, status?: string | null) =>
    status
      ? h.query
      : { data: { statuses_available: ["pending"], boards: [] }, isLoading: false, error: null, refetch: () => undefined },
  useBoardSweep: () => ({ isLoading: false, error: null, data: undefined, refetch: () => undefined }),
}));

import Boards from "./Boards";

function render(): string {
  return renderToStaticMarkup(
    createElement(
      MemoryRouter,
      { initialEntries: ["/r/demo/~boards?status=pending"] },
      createElement(Routes, null, createElement(Route, { path: "/r/:repo/~boards", element: createElement(Boards) })),
    ),
  );
}

describe("Boards list states", () => {
  beforeEach(() => {
    h.query = { data: { boards: [] }, isLoading: false, error: null, refetch: () => undefined };
  });

  it("an empty filtered list blames the filter and offers the way out", () => {
    const out = render();
    expect(out).toContain("No pending boards");
    expect(out).toContain('href="/r/demo/~boards"');
    expect(out).not.toContain("No boards yet");
  });

  it("the block under the list waits for the list", () => {
    expect(render()).toContain("data-kbc-boards-legacy-link");
    h.query = { ...h.query, data: undefined, isLoading: true };
    expect(render()).not.toContain("data-kbc-boards-legacy-link");
  });

  it("a failed read offers a retry and claims nothing about the boards", () => {
    h.query = { ...h.query, data: undefined, error: new Error("index busy") };
    const out = render();
    expect(out).toContain("index busy");
    expect(out).toContain('data-kb-action="retry"');
    expect(out).not.toContain("No pending boards");
  });
});
