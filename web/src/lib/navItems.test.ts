import { describe, expect, it } from "vitest";
import { keepScope } from "../terminal/hub/scopeHere";
import {
  LISTS_TABS,
  NAV_ITEMS,
  matchActiveNavItem,
  resolveNavItems,
  tabBarItems,
  withKb,
} from "./navItems";

// Every route in app.tsx, mapped to the door that must light for it (null =
// no door: chrome-level pages).
const ROUTES: [string, string | null][] = [
  ["/", "library"],
  ["/a/mem/pref-tabs.html", "library"],
  ["/search", "search"],
  ["/memory", "memory"],
  ["/sessions", "worklog"],
  ["/slates", "worklog"],
  ["/slates/kb", "worklog"],
  ["/replay/mem/abc", "worklog"],
  ["/day", "worklog"],
  ["/terminals", "terminals"],
  ["/terminals/t1", "terminals"],
  ["/term/t1", "terminals"],
  ["/terminalsx", null],
  ["/lists", "library"],
  ["/lists/mem/abc", "library"],
  ["/board/mem/abc", "library"],
  ["/notes", "library"],
  ["/review-notes", "library"],
  ["/settings", null],
  ["/inbox", null],
  ["/anchors", null],
  ["/stale-anchors", null],
  ["/ambient", null],
  // prefix matching must be on path SEGMENTS
  ["/listsx", null],
  ["/sessionsfoo", null],
];

describe("NAV_ITEMS (MENU5: five doors)", () => {
  it("is exactly Terminals, Worklog, Library, Search, Memory: Lists and Notes have no door", () => {
    expect(NAV_ITEMS.map((i) => i.label)).toEqual(["Terminals", "Worklog", "Library", "Search", "Memory"]);
  });

  it.each(ROUTES)("%s lights %s", (path, door) => {
    expect(matchActiveNavItem(path)?.id ?? null).toBe(door);
  });

  it("the boards light Terminals for a caller who has them, and nothing else moves", () => {
    const s = { terminalAdmitted: true, blockedTerms: 0 };
    const items = resolveNavItems(NAV_ITEMS, s);
    for (const [path, door] of ROUTES) {
      const want = path.startsWith("/slates") ? "terminals" : door;
      expect(matchActiveNavItem(path, items)?.id ?? null, path).toBe(want);
      expect(NAV_ITEMS.filter((i) => i.isActive(path, s)).length, path).toBeLessThanOrEqual(1);
    }
  });

  it("never lights two doors for one route", () => {
    for (const [path] of ROUTES) {
      expect(NAV_ITEMS.filter((i) => i.isActive(path)).length).toBeLessThanOrEqual(1);
    }
  });

  it("carries the active kb into the doors, not into Memory (it would narrow it); the Library drops view and filters", () => {
    const hrefs = Object.fromEntries(
      NAV_ITEMS.map((i) => [i.id, i.href({ kb: "mem" })]),
    );
    expect(hrefs).toEqual({
      library: "/?kb=mem",
      search: "/search?kb=mem",
      memory: "/memory",
      worklog: "/sessions?kb=mem",
      terminals: "/terminals",
    });
    expect(NAV_ITEMS.find((i) => i.id === "library")!.href({ kb: null })).toBe("/");
  });

  it("Terminals keeps what this window is about, and leads to its last terminal from a page that shows none", () => {
    const door = NAV_ITEMS.find((i) => i.id === "terminals")!;
    expect(door.state?.("/search")).toBeUndefined();
    keepScope("/terminals", "?project=kb");
    try {
      expect(door.href({ kb: null })).toBe("/terminals?project=kb");
      expect(door.state?.("/search")).toEqual({ openLast: true });
      expect(door.state?.("/terminals/_review")).toEqual({ openLast: true });
      // From a terminal the door is the way to the list.
      expect(door.state?.("/terminals/t1")).toBeUndefined();
      expect(door.state?.("/terminals")).toBeUndefined();
      // On a phone a project is a filter of one page.
      expect(door.href({ kb: null, everything: true })).toBe("/terminals");
    } finally {
      keepScope("/terminals", "");
    }
  });

  it("keeps the e2e hooks the old tabs carried", () => {
    const t = Object.fromEntries(NAV_ITEMS.map((i) => [i.id, i.testid]));
    expect(t.search).toBe("header-search-tab");
    expect(t.worklog).toBe("header-sessions-tab");
    expect(t.terminals).toBe("header-terminals-tab");
  });
});

describe("sub-nav rows", () => {
  it("Lists row: Lists and Notes, Notes keeps its testid", () => {
    const [lists, notes] = LISTS_TABS;
    expect(lists.href({ kb: null })).toBe("/lists");
    expect(notes.href({ kb: "mem" })).toBe("/notes?kb=mem");
    expect(notes.testid).toBe("header-notes-tab");
    expect(lists.isActive("/board/mem/x")).toBe(true);
    expect(lists.isActive("/notes")).toBe(false);
    expect(notes.isActive("/notes")).toBe(true);
  });

  it("withKb joins with & when the path already has a query", () => {
    expect(withKb("/x?a=1", "k b")).toBe("/x?a=1&kb=k%20b");
  });
});

describe("tabBarItems (PH2SHELLA: the phone tab bar)", () => {
  it("admitted: Terminals, Worklog, Library, Inbox, More", () => {
    expect(tabBarItems({ terminalAdmitted: true, blockedTerms: 0 })).toEqual([
      "terminals",
      "worklog",
      "library",
      "inbox",
      "more",
    ]);
  });

  it("not admitted: the same without Terminals; Memory is in More", () => {
    for (const blockedTerms of [0, 4]) {
      expect(tabBarItems({ terminalAdmitted: false, blockedTerms })).toEqual(["worklog", "library", "inbox", "more"]);
    }
  });
});
