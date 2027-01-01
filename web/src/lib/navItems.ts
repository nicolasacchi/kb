import type { FunctionComponent } from "react";
import { Icon } from "@kb/ui/icons";
import { namesScope, scopeHere } from "../terminal/hub/scopeHere";
import { buildHubUrl } from "../terminal/hub/termHub";
import { OPEN_LAST } from "../terminal/hub/openLast";

// OL-L2 — the ONE destination catalogue for the SPA's primary nav: five
// labelled DOORS, in this order: Terminals · Worklog · Library · Search · Memory
// (four for a caller without terminals). Lists and Notes have no door: the
// Library links to them.
// Consumed by the desktop Header's door strip and the mobile sheet's NavList
// so the two never drift. (Settings / theme / saved-queries are chrome-level actions each
// consumer renders separately.)
//
// A door owns a FAMILY of routes: `isActive` lights it on every route of its
// family. Lists and Notes are of the Library's family and have a sub-nav row
// (`LISTS_TABS`) so the two stay one click apart. The Library's
// views (grid, list, atlas, press, history, canvas) are not doors; they are
// chosen with `?view=` (and the `g` chords) inside the Library.

export type NavId = "library" | "search" | "memory" | "worklog" | "terminals";

// Context handed to every href builder: the document corpus the page is about,
// with no first-kb fallback (see useNavKb). A non-null kb
// is carried into the destination so navigating between sections keeps the
// user's space; a null kb leaves the URL kb-less so an unscoped view stays
// clean.
// `everything`: the doors of a phone, where a project is a filter of one page and not what the window is about.
export type NavHrefCtx = { kb: string | null; everything?: boolean };

// Append ?kb= (or &kb= when the path already carries a query) to a
// destination, URI-encoding the value. A null kb returns the path untouched.
export function withKb(path: string, kb: string | null): string {
  if (!kb) return path;
  const sep = path.includes("?") ? "&" : "?";
  return `${path}${sep}kb=${encodeURIComponent(kb)}`;
}

/// True when `pathname` is `base` or lies beneath it (`/lists` matches
/// `/lists` and `/lists/kb/id`, never `/listsx`).
export function underPath(pathname: string, base: string): boolean {
  return pathname === base || pathname.startsWith(`${base}/`);
}

// Client-derived state the optional `badge` / `visible` fields read. Both come
// from queries the SPA already runs (never a new fetch); see useNavState.
export type NavState = { terminalAdmitted: boolean; blockedTerms: number };

export type NavItem = {
  id: NavId;
  label: string;
  Glyph: FunctionComponent;
  href: (ctx: NavHrefCtx) => string;
  // Router state for the link, by the path of the page it stands on.
  state?: (pathname: string) => unknown;
  // Pure on the pathname and the nav state: no door depends on query params. Without a state the caller is one without
  // terminals.
  isActive: (pathname: string, s?: NavState) => boolean;
  // Preserve existing e2e selectors when a door grows a test hook.
  testid?: string;
  // Optional attention count: a number or a function of NavState. Hidden at 0.
  badge?: number | ((s: NavState) => number);
  // Optional visibility; absent = visible. A hidden door is absent from every
  // surface (strip, mobile list, palette) and never lights.
  visible?: boolean | ((s: NavState) => boolean);
  // Optional Cmd+K row for the door.
  cmdk?: { label: string; hint: string; kbd?: string };
};

/// The spoken form of a door's attention count ("3 need attention"). Pure and
/// shared by every nav surface so the strip and the sheet read alike.
export function needsAttentionText(n: number): string {
  return n === 1 ? "1 needs attention" : `${n} need attention`;
}

/// Its `isActive` already knows the state it was resolved with.
export type ResolvedNavItem = NavItem & { badge: number };

function normaliseBadge(n: unknown): number {
  return typeof n === "number" && Number.isFinite(n) && n > 0 ? Math.floor(n) : 0;
}

/// The ONE resolver every nav surface reads: drops hidden items, normalises
/// badges to integers >= 0. Pure; order preserved; input not mutated.
export function resolveNavItems(
  items: NavItem[],
  s: NavState,
): ResolvedNavItem[] {
  const out: ResolvedNavItem[] = [];
  for (const item of items) {
    const v = item.visible;
    const shown = v === undefined ? true : typeof v === "function" ? v(s) : v;
    if (!shown) continue;
    const b = typeof item.badge === "function" ? item.badge(s) : item.badge;
    out.push({ ...item, badge: normaliseBadge(b), isActive: (p) => item.isActive(p, s) });
  }
  return out;
}

/// The door that leads to the boards: Terminals for a caller who has them (its page shows their questions and links to
/// them), the Worklog for any other.
const boardsUnder = (p: string, door: "terminals" | "worklog", s?: NavState): boolean =>
  underPath(p, "/slates") && door === (s?.terminalAdmitted ? "terminals" : "worklog");

export const NAV_ITEMS: NavItem[] = [
  {
    // HUBDOOR — the hub of kb-term terminals. Daemon-wide (no `?kb=`), shown only
    // to a terminal-admitted caller; the badge counts blocked terminal rows.
    id: "terminals",
    label: "Terminals",
    Glyph: Icon.TerminalHub,
    // In a window of one project or group the door keeps it, and leads to its last terminal from a page that shows none.
    href: ({ everything = false }) => buildHubUrl(everything ? { scope: null } : {}),
    state: (p) => (scopeHere() === null || namesScope(p) ? undefined : OPEN_LAST),
    isActive: (p, s) => underPath(p, "/terminals") || underPath(p, "/term") || boardsUnder(p, "terminals", s),
    visible: (s) => s.terminalAdmitted,
    badge: (s) => s.blockedTerms,
    testid: "header-terminals-tab",
    cmdk: { label: "Terminals", hint: "Go to terminals" },
  },
  {
    // What was done, the page of each session and its replay; the Slates only without terminals. `/day` moves here.
    id: "worklog",
    label: "Worklog",
    Glyph: Icon.Calendar,
    href: ({ kb }) => withKb("/sessions", kb),
    isActive: (p, s) =>
      underPath(p, "/sessions") ||
      boardsUnder(p, "worklog", s) ||
      underPath(p, "/replay") ||
      underPath(p, "/day"),
    testid: "header-sessions-tab",
  },
  {
    // The gallery root. The href is the bare root (+ kb): it drops `?view=`
    // and every filter, so the door always lands on the default Library; a
    // view is picked inside it. The reader (/a/...) belongs to the Library, and
    // so do reading lists, their boards and Notes: the Library links to them.
    id: "library",
    label: "Library",
    Glyph: Icon.Grid,
    href: ({ kb }) => withKb("/", kb),
    isActive: (p) =>
      p === "/" || ["/a", "/lists", "/notes", "/review-notes", "/board"].some((base) => underPath(p, base)),
  },
  {
    // The full search page (deeper than the Cmd+K popup).
    id: "search",
    label: "Search",
    Glyph: Icon.Search,
    href: ({ kb }) => withKb("/search", kb),
    isActive: (p) => p === "/search",
    testid: "header-search-tab",
  },
  {
    id: "memory",
    label: "Memory",
    Glyph: Icon.Brain,
    // No kb: `/memory?kb=X` means "only the memories visible to X", and a door
    // must not narrow the page without saying so.
    href: () => "/memory",
    isActive: (p) => p === "/memory",
  },
];

// PH2SHELLA - the phone tab bar. Pure on NavState so both callers are testable
// without a render: Terminals (only for an admitted caller), Worklog, Library,
// Inbox, More. Search is the icon at the top and Memory is in More.
export type TabId = "terminals" | "worklog" | "library" | "inbox" | "more";

export function tabBarItems(s: NavState): TabId[] {
  const rest: TabId[] = ["worklog", "library", "inbox", "more"];
  return s.terminalAdmitted ? ["terminals", ...rest] : rest;
}

/// The door that lights for `pathname`, or null (settings, inbox, anchors…).
export function matchActiveNavItem(
  pathname: string,
  items: NavItem[] = NAV_ITEMS,
): NavItem | null {
  return items.find((item) => item.isActive(pathname)) ?? null;
}

// ── sub-nav rows ──────────────────────────────────────────────────────────
// One row at the top of a family's pages keeps its members together.
export type SectionTab = {
  id: string;
  label: string;
  href: (ctx: NavHrefCtx) => string;
  isActive: (pathname: string) => boolean;
  testid: string;
};

export const LISTS_TABS: SectionTab[] = [
  {
    id: "lists",
    label: "Lists",
    href: ({ kb }) => withKb("/lists", kb),
    isActive: (p) => underPath(p, "/lists") || underPath(p, "/board"),
    testid: "lists-tab-lists",
  },
  {
    id: "notes",
    label: "Notes",
    href: ({ kb }) => withKb("/notes", kb),
    isActive: (p) => underPath(p, "/notes"),
    testid: "header-notes-tab",
  },
];
