import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

const h = vi.hoisted(() => ({ mode: "recording" }));
vi.mock("../../commands/CommandRoot", () => ({ useCommandHandlers: () => {} }));
vi.mock("../../hooks/useTrails", () => ({
  normalizeTrailMode: (m: string) => m,
  useSetTrailState: () => ({ mutate: () => {}, isPending: false }),
  useTrailState: () => ({
    data: { enabled: true, mutable: true, mode: h.mode, modes_available: [], notes: [], retention_days: 0, step_granularity_secs: 5 },
  }),
}));

import TrailIndicator from "./TrailIndicator";

// DK-CODE-A fix round - the component, not just the mapping: the state shape
// renders AND the words stay in the DOM (clipped by CSS) as the button text.
describe("TrailIndicator render", () => {
  it("recording renders the StateMark and the label text", () => {
    h.mode = "recording";
    const out = renderToStaticMarkup(createElement(TrailIndicator));
    expect(out).toContain("kb-statemark");
    expect(out).toContain('class="kbc-trailind__label">Recording<');
  });

  it("off renders the label but no StateMark", () => {
    h.mode = "off";
    const out = renderToStaticMarkup(createElement(TrailIndicator));
    expect(out).not.toContain("kb-statemark");
    expect(out).toContain(">Trail off<");
  });
});
