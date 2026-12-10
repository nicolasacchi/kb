import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it, vi } from "vitest";

const h = vi.hoisted(() => ({ mobile: false }));
vi.mock("../hooks/useIsMobile", () => ({ useIsMobile: () => h.mobile }));
vi.mock("../commands/CommandRoot", () => ({ useCommands: () => ({ run: () => {} }) }));

import RefChip from "./RefChip";

// DK-CODE-A fix round - the phone Spine keeps main's chip class (its CSS and
// 44 px touch rule are phone-owned); only the desktop Spine wears the pill.
describe("RefChip", () => {
  const render = (mobile: boolean) => {
    h.mobile = mobile;
    return renderToStaticMarkup(
      createElement(
        MemoryRouter,
        { initialEntries: ["/r/x/blob/src/a.ts?ref=main"] },
        createElement(RefChip),
      ),
    );
  };

  it("phone keeps the pre-DESKUI class pair", () => {
    const out = render(true);
    expect(out).toContain('class="kbc-topbar__chip kbc-topbar__ref is-active"');
    expect(out).not.toContain("kbc-spinechip");
  });

  it("desktop wears the Spine chip", () => {
    const out = render(false);
    expect(out).toContain("kbc-spinechip kbc-topbar__ref is-active");
    expect(out).not.toContain("kbc-topbar__chip");
  });
});
