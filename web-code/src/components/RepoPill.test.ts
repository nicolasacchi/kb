import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it, vi } from "vitest";

const h = vi.hoisted(() => ({ explicit: null as string | null }));
vi.mock("../hooks/useActiveRepo", () => ({
  useExplicitRepo: () => h.explicit,
  useActiveRepo: () => h.explicit,
}));
vi.mock("../hooks/useRepos", () => ({ useRepos: () => ({ data: { repos: [] }, isLoading: false, error: null }) }));

import RepoPill from "./RepoPill";

// DK-CODE-A - the accent "R" square is the Home glyph; every hook is kept.
describe("RepoPill", () => {
  const render = () => renderToStaticMarkup(createElement(MemoryRouter, null, createElement(RepoPill)));

  it("the home link carries an icon, not the R square, and keeps its name and hook", () => {
    h.explicit = "kb";
    const out = render();
    expect(out).not.toContain("kbc-repopill-r");
    const home = /<a\b[^>]*data-kbc-repopill-home[^>]*>[\s\S]*?<\/a>/.exec(out)?.[0] ?? "";
    expect(home).toContain('aria-label="All repos"');
    expect(home).toContain("<svg");
  });

  it("scoped and unscoped keep data-scope and the name", () => {
    h.explicit = "kb";
    expect(render()).toContain('data-scope="one"');
    h.explicit = null;
    const out = render();
    expect(out).toContain('data-scope="unscoped"');
    expect(out).toContain("kbc-repopill--unscoped");
  });
});
