import { createElement as h } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { StaticRouter } from "react-router";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { describe, expect, it } from "vitest";
import type { RepoListEntry } from "../../api/types";
import DaemonStatus from "./DaemonStatus";
import RepoCard, { PHONE_BRANCH_ROWS, phoneFooterCells, watcherMark } from "./RepoCard";

const repo: RepoListEntry = {
  name: "fixture",
  path: "/repos/fixture",
  file_count: 1,
  symbol_count: 2,
  head: null,
  watcher: "watching",
  intel: null,
  catching_up: false,
  settled_at: null,
};

function markup(el: ReturnType<typeof h>): string {
  const client = new QueryClient();
  try {
    return renderToStaticMarkup(
      h(QueryClientProvider, { client }, h(StaticRouter, { location: "/" }, el)),
    );
  } finally {
    client.clear();
  }
}

describe("Home slimming (OL-C7)", () => {
  it("RepoCard no longer carries the Continue/Recent duplicates or store diagnostics", () => {
    const html = markup(h(RepoCard, { repo }));
    expect(html).not.toContain("data-kbc-home-continue");
    expect(html).not.toContain("data-kbc-home-recent");
    expect(html).not.toContain("data-kbc-home-store");
    expect(html).not.toContain("Fetch credential");
    expect(html).toContain("data-kbc-home-branches");
  });

  it("Daemon status is one link to Settings, with no diagnostics body", () => {
    const html = markup(h(DaemonStatus));
    expect(html).not.toContain("<details");
    expect(html).toContain('href="/~settings"');
    expect(html).toContain("Daemon status");
    expect(html).not.toContain("data-kbc-home-store");
  });
});

// PH2-CSHELL - the phone RepoCard footer: six icon cells, the same
// destinations in the same order as the desktop caption links, each with a
// stable accessible name. Under node (no window) the card renders its desktop
// tree, so the phone branch is pinned through its pure helpers.
describe("RepoCard phone footer (PH2-CSHELL)", () => {
  it("six cells, in desktop order, each with a name and a route", () => {
    const cells = phoneFooterCells("fixture");
    expect(cells.map((c) => c.key)).toEqual(["branches", "compare", "todos", "hotspots", "reviews", "search"]);
    expect(cells.map((c) => c.label)).toEqual([
      "Branches",
      "Compare",
      "TODOs",
      "Hotspots",
      "Reviews",
      "Search in fixture",
    ]);
    for (const c of cells) expect(c.to).toContain("fixture");
  });

  it("the desktop footer keeps the six caption links (no cells)", () => {
    const html = markup(h(RepoCard, { repo }));
    expect(html).toContain("kbc-home-card__links");
    expect(html).not.toContain("data-kbc-home-footer-cells");
    expect(html).toContain("kbc-repopopover__badge--watching");
  });

  it("the branches disclosure shows two rows and the watcher is a shape", () => {
    expect(PHONE_BRANCH_ROWS).toBe(2);
    expect(watcherMark("watching")).toBe("working");
    expect(watcherMark("polling")).toBe("idle");
    expect(watcherMark("gated")).toBe("ended");
  });
});
