import { describe, expect, it, vi } from "vitest";
import { renderToString } from "react-dom/server";
import { MemoryRouter } from "react-router-dom";
import BottomTabBar from "./BottomTabBar";
import { NAV_ITEMS, resolveNavItems } from "../../lib/navItems";

// PH2SHELLA - the phone tab bar, rendered on the server: five tabs for an
// admitted and for a non-admitted caller, no Search or Capture button (both
// moved to the Spine), links named and marked current, the Inbox badge reading
// the ["inbox"] cache and the More mark only for a degraded daemon or warnings.
const st = vi.hoisted(() => ({
  admitted: true,
  blocked: 0,
  inbox: 0,
  phase: "idle" as string,
}));
vi.mock("../../hooks/useActiveKb", () => ({ useExplicitKb: () => null }));
vi.mock("../../hooks/useNavState", () => {
  const state = () => ({ terminalAdmitted: st.admitted, blockedTerms: st.blocked });
  return {
    useNavState: state,
    useNavItems: () => resolveNavItems(NAV_ITEMS, state()),
  };
});
vi.mock("../../hooks/useInbox", () => ({ useInbox: () => ({ totalOpen: st.inbox }) }));
vi.mock("../../hooks/useDaemonStatus", () => ({ useDaemonStatus: () => ({ phase: st.phase }) }));

const render = (path = "/", warnings: string[] = []) =>
  renderToString(
    <MemoryRouter initialEntries={[path]}>
      <BottomTabBar onToggleDrawer={() => {}} warnings={warnings} />
    </MemoryRouter>,
  );

const tabs = (html: string) => [...html.matchAll(/data-kb-tab="([a-z]+)"/g)].map((m) => m[1]);

describe("BottomTabBar (PH2SHELLA)", () => {
  it("admitted: Library, Sessions, Terminals, Inbox, More", () => {
    st.admitted = true;
    expect(tabs(render())).toEqual(["library", "worklog", "terminals", "inbox", "more"]);
    const html = render();
    for (const label of ["Library", "Sessions", "Terminals", "Inbox", "More"]) {
      expect(html).toContain(`<span>${label}</span>`);
    }
    expect(html).not.toContain("<span>Memory</span>");
  });

  it("not admitted: Memory takes the Terminals slot, still five tabs", () => {
    st.admitted = false;
    const t = tabs(render());
    expect(t).toEqual(["library", "worklog", "memory", "inbox", "more"]);
    expect(render()).not.toContain("<span>Terminals</span>");
    st.admitted = true;
  });

  it("has no Search tab and no Capture button (both live in the Spine now)", () => {
    const html = render();
    expect(html).not.toContain('data-kb-act="capture"');
    expect(html).not.toContain("<span>Search</span>");
    expect(html).not.toContain("<span>Capture</span>");
    expect(html).not.toContain("<span>Lists</span>");
  });

  it("every tab has an aria-label, and the current one is aria-current", () => {
    const html = render("/sessions");
    const links = [...html.matchAll(/<a [^>]*kb-tabbar__tab[^>]*>/g)].map((m) => m[0]);
    expect(links.length).toBe(4);
    for (const l of links) expect(l).toMatch(/aria-label="[^"]+"/);
    const current = links.filter((l) => l.includes('aria-current="page"'));
    expect(current).toHaveLength(1);
    expect(current[0]).toContain('data-kb-tab="worklog"');
    expect(html).toContain('aria-label="More"');
  });

  it("the Inbox badge shows totalOpen and its name carries the count", () => {
    st.inbox = 7;
    const html = render();
    expect(html).toMatch(/data-testid="tabbar-badge-inbox"[^>]*>7</);
    expect(html).toContain('aria-label="Inbox, 7 open"');
    // Three digits have no room beside the glyph; the name still says the whole number.
    st.inbox = 128;
    expect(render()).toMatch(/data-testid="tabbar-badge-inbox"[^>]*>99\+</);
    expect(render()).toContain('aria-label="Inbox, 128 open"');
    st.inbox = 0;
    expect(render()).not.toContain("tabbar-badge-inbox");
  });

  it("the Terminals badge counts blocked terminals", () => {
    st.blocked = 2;
    const html = render();
    expect(html).toMatch(/data-testid="tabbar-badge-terminals"[^>]*>2</);
    expect(html).toContain('aria-label="Terminals, 2 need attention"');
    st.blocked = 0;
  });

  it("the More mark shows only for a degraded daemon, or warnings", () => {
    expect(render()).not.toContain("tabbar-more-mark");
    st.phase = "indexing";
    expect(render()).not.toContain("tabbar-more-mark");
    st.phase = "degraded";
    expect(render()).toContain("tabbar-more-mark");
    st.phase = "disconnected";
    expect(render()).not.toContain("tabbar-more-mark");
    st.phase = "idle";
    expect(render("/", ["env drift"])).toContain("tabbar-more-mark");
  });
});
