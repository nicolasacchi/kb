// Which page of the app is open, as one word, and the beacon that says so to
// this daemon (`POST /api/metrics/page`). The word is all that is sent with the
// device: never an address, a query, an id or a title. The list of words is the
// daemon's (`crates/kb-server/src/usage_counts.rs`, PAGES).

import { isSafeMode } from "./safeMode";

export type PageWord =
  | "front"
  | "library"
  | "document"
  | "search"
  | "memory"
  | "worklog"
  | "session"
  | "day"
  | "slates"
  | "slate"
  | "terminals"
  | "terminal"
  | "lists"
  | "list"
  | "notes"
  | "inbox"
  | "dispatch"
  | "guests"
  | "settings"
  | "other";

export type PageDevice = "phone" | "computer";

/// The pages that are a whole address.
const EXACT: Record<string, PageWord> = {
  "/search": "search",
  "/memory": "memory",
  "/sessions": "worklog",
  "/day": "day",
  "/slates": "slates",
  "/terminals": "terminals",
  "/lists": "lists",
  "/notes": "notes",
  "/inbox": "inbox",
  "/dispatch": "dispatch",
  "/guests": "guests",
  "/settings": "settings",
};

export function pageOf(pathname: string, search: string): PageWord {
  const path = pathname.replace(/\/+$/, "") || "/";
  if (path === "/") return new URLSearchParams(search).get("kb") ? "library" : "front";
  if (Object.hasOwn(EXACT, path)) return EXACT[path];
  const [head, ...rest] = path.slice(1).split("/");
  // The way into a window of one project or group: it is the Terminals page a moment later.
  if (head === "w" && rest.length === 2) return "terminals";
  if (head === "a" && rest.length >= 2) return "document";
  if (head === "sessions" && rest.length === 1) return "session";
  if (head === "slates" && rest.length === 1) return "slate";
  // `/terminals/_review` and its neighbours are pages about several terminals,
  // not one terminal and not the list: they stay "other".
  if ((head === "terminals" || head === "term") && rest.length === 1) {
    return rest[0].startsWith("_") ? "other" : "terminal";
  }
  if ((head === "lists" || head === "board") && rest.length === 2) return "list";
  return "other";
}

/// The words where another address is another page: a second document is a new
/// opening, a changed filter in the Library is not.
const PER_ADDRESS: ReadonlySet<PageWord> = new Set<PageWord>(["document", "session", "terminal", "slate", "list"]);

/// What one opening is: two addresses with the same key count once. It stays
/// in the browser.
export function pageKey(pathname: string, search: string): string {
  const word = pageOf(pathname, search);
  return PER_ADDRESS.has(word) ? `${word} ${pathname}` : word;
}

/// Say that a page was opened. Nothing in safe mode, nothing from an automated
/// browser, and a failure is silent: no toast, no retry, no error report.
export function sendPageOpened(page: PageWord, device: PageDevice): void {
  if (isSafeMode() || navigator.webdriver) return;
  try {
    void fetch("/api/metrics/page", {
      method: "POST",
      headers: { "Content-Type": "application/json", "X-Requested-By": "kb-spa" },
      body: JSON.stringify({ page, device }),
      keepalive: true,
    }).catch(() => {});
  } catch {
    // no fetch, or a refused one: the count is missed
  }
}
