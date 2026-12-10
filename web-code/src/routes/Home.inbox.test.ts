import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it, vi } from "vitest";

const h = vi.hoisted(() => ({ attention: null as number | null }));
vi.mock("../hooks/useInboxAttention", () => ({ useInboxAttention: () => h.attention }));
vi.mock("../hooks/useIsMobile", () => ({ useIsMobile: () => false }));
vi.mock("../hooks/useRepos", () => ({
  useRepos: () => ({ data: { repos: [] }, isLoading: false, error: null }),
}));
vi.mock("../components/home/DaemonStatus", () => ({ default: () => null }));
vi.mock("../components/home/HomeContinue", () => ({ default: () => null }));
vi.mock("../components/home/HomeNeedsYou", () => ({ default: () => null }));

import Home from "./Home";

// DK-CODE-A - Home carries ONE counted Inbox link on desktop; the count is the
// cached attention number and is absent for unknown (null) and zero.
describe("Home inbox link", () => {
  const render = (n: number | null) => {
    h.attention = n;
    return renderToStaticMarkup(createElement(MemoryRouter, null, createElement(Home)));
  };

  it("renders one Inbox link with the count when attention > 0", () => {
    const out = render(3);
    expect(out.match(/data-kbc-home-inbox(?!-)/g)).toHaveLength(1);
    expect(out).toMatch(/data-kbc-home-inbox-count[^>]*>3</);
  });

  it("renders no count for null or 0", () => {
    expect(render(null)).not.toContain("data-kbc-home-inbox-count");
    expect(render(0)).not.toContain("data-kbc-home-inbox-count");
  });
});
