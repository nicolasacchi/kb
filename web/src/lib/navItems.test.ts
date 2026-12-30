import { describe, expect, it } from "vitest";
import {
  LISTS_TABS,
  NAV_ITEMS,
  WORKLOG_TABS,
  matchActiveNavItem,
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
  ["/lists", "lists"],
  ["/lists/mem/abc", "lists"],
  ["/board/mem/abc", "lists"],
  ["/notes", "lists"],
  ["/settings", null],
  ["/inbox", null],
  ["/anchors", null],
  ["/stale-anchors", null],
  ["/review-notes", null],
  ["/ambient", null],
  // prefix matching must be on path SEGMENTS
  ["/listsx", null],
  ["/sessionsfoo", null],
];

describe("NAV_ITEMS (OL-L2 + HUBDOOR: six doors)", () => {
  it("is exactly Library, Search, Memory, Worklog, Terminals, Lists", () => {
    expect(NAV_ITEMS.map((i) => i.label)).toEqual([
      "Library",
      "Search",
      "Memory",
      "Worklog",
      "Terminals",
      "Lists",
    ]);
  });

  it.each(ROUTES)("%s lights %s", (path, door) => {
    expect(matchActiveNavItem(path)?.id ?? null).toBe(door);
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
      lists: "/lists?kb=mem",
    });
    expect(NAV_ITEMS.find((i) => i.id === "library")!.href({ kb: null })).toBe("/");
  });

  it("keeps the e2e hooks the old tabs carried", () => {
    const t = Object.fromEntries(NAV_ITEMS.map((i) => [i.id, i.testid]));
    expect(t.search).toBe("header-search-tab");
    expect(t.worklog).toBe("header-sessions-tab");
    expect(t.terminals).toBe("header-terminals-tab");
  });
});

describe("sub-nav rows", () => {
  it("Worklog row: Sessions (kb-scoped) and Slates (never kb-scoped), each lit on its own routes", () => {
    const [sessions, slates, day] = WORKLOG_TABS;
    expect(sessions.href({ kb: "mem" })).toBe("/sessions?kb=mem");
    expect(slates.href({ kb: "mem" })).toBe("/slates");
    expect(slates.testid).toBe("header-slates-tab");
    expect(sessions.isActive("/replay/mem/x")).toBe(true);
    expect(sessions.isActive("/slates")).toBe(false);
    expect(slates.isActive("/slates/p")).toBe(true);
    // A day is of all projects, so no kb is carried into it either.
    expect(day.href({ kb: "mem" })).toBe("/day");
    expect(day.isActive("/day")).toBe(true);
    expect(sessions.isActive("/day")).toBe(false);
  });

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
  it("admitted: Library, Sessions, Terminals, Inbox, More", () => {
    expect(tabBarItems({ terminalAdmitted: true, blockedTerms: 0 })).toEqual([
      "library",
      "worklog",
      "terminals",
      "inbox",
      "more",
    ]);
  });

  it("not admitted: Memory takes the third slot, so there is no hole", () => {
    expect(tabBarItems({ terminalAdmitted: false, blockedTerms: 0 })).toEqual([
      "library",
      "worklog",
      "memory",
      "inbox",
      "more",
    ]);
  });

  it("is always five and never Terminals and Memory together", () => {
    for (const terminalAdmitted of [true, false]) {
      for (const blockedTerms of [0, 4]) {
        const t = tabBarItems({ terminalAdmitted, blockedTerms });
        expect(t).toHaveLength(5);
        expect(t.includes("terminals") && t.includes("memory")).toBe(false);
        expect(t.includes("terminals") || t.includes("memory")).toBe(true);
      }
    }
  });
});
