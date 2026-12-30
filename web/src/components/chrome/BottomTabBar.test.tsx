import { describe, expect, it, vi } from "vitest";
import { renderToString } from "react-dom/server";
import { MemoryRouter } from "react-router-dom";
import BottomTabBar from "./BottomTabBar";
import { Icon } from "@kb/ui/icons";
import { NAV_ITEMS, resolveNavItems } from "../../lib/navItems";

// PH2SHELLA - the phone tab bar, rendered on the server: five tabs for an
// admitted caller and four for a non-admitted one, no Search or Capture button (both
// moved to the Spine), links named and marked current, the Inbox badge reading
// the ["inbox"] cache and the More mark only for a degraded daemon or warnings.
const st = vi.hoisted(() => ({
  admitted: true,
  blocked: 0,
  inbox: 0,
  phase: "idle" as string,
}));
vi.mock("../../hooks/useDocumentKb", () => ({ useNavKb: () => null }));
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
  it("admitted: Terminals, Worklog, Library, Inbox, More", () => {
    st.admitted = true;
    expect(tabs(render())).toEqual(["terminals", "worklog", "library", "inbox", "more"]);
    const html = render();
    for (const label of ["Terminals", "Worklog", "Library", "Inbox", "More"]) {
      expect(html).toContain(`<span>${label}</span>`);
    }
    expect(html).not.toContain("<span>Memory</span>");
  });

  it("not admitted: the same without Terminals, and Memory is not in the bar", () => {
    st.admitted = false;
    expect(tabs(render())).toEqual(["worklog", "library", "inbox", "more"]);
    expect(render()).not.toContain("<span>Terminals</span>");
    expect(render()).not.toContain("<span>Memory</span>");
    st.admitted = true;
  });

  it("Library is lit on Lists, Notes and a board, which it leads to", () => {
    for (const path of ["/lists", "/lists/notes/l1", "/notes", "/board/notes/l1"]) {
      expect(render(path).match(/<a [^>]*data-kb-tab="library"[^>]*>/)![0], path).toContain('aria-current="page"');
    }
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

  it("Worklog has the name, the glyph and the active routes of the desktop door, on every address of it", () => {
    const item = NAV_ITEMS.find((i) => i.id === "worklog")!;
    const glyph = renderToString(<item.Glyph />).match(/<svg[^>]*>(.*)<\/svg>/)![1];
    for (const path of ["/sessions", "/sessions/s1", "/slates", "/slates/demo", "/replay/notes/s1", "/day", "/memory", "/"]) {
      const tab = render(path).match(/<a [^>]*data-kb-tab="worklog"[^>]*>.*?<\/a>/)![0];
      expect(tab, path).toContain(`<span>${item.label}</span>`);
      expect(tab, path).toContain(glyph);
      expect(tab.includes('aria-current="page"'), path).toBe(item.isActive(path, { terminalAdmitted: st.admitted, blockedTerms: 0 }));
    }
    // A calendar: the past, not a terminal.
    expect(item.label).toBe("Worklog");
    expect(item.Glyph).toBe(Icon.Calendar);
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
