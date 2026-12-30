import type { DocSummary } from "../api/client";

// The words and the small decisions of the Library (routes/gallery.tsx). Pure: clocks and the last visit come in.

/** Any of these in the address and the Library lists what was asked for, instead of its opening page. */
const FILTER_PARAMS = ["folder", "tags", "caps", "q", "category", "read", "from", "to", "ids", "index"] as const;

type Params = Pick<URLSearchParams, "get">;

/** True when the address asks for a part of the corpus. */
export function isFiltered(params: Params): boolean {
  return FILTER_PARAMS.some((k) => !!params.get(k)) || (params.get("since") || "all") !== "all";
}

/** The opening page (Continue reading, then the folders): no filter, no folder, the order the page itself chose. */
export function isPlainLibrary(params: Params): boolean {
  return !isFiltered(params) && (params.get("sort") || "recent") === "recent" && !params.get("dir");
}

/** What is left in the address when the filters go: the folder and the view stay, they are where you are. */
export const NO_FILTERS: Record<string, null> = Object.fromEntries(
  [...FILTER_PARAMS.filter((k) => k !== "folder"), "since"].map((k) => [k, null]),
);

export type ReadFacts = Pick<
  DocSummary,
  "read_state" | "read_pct" | "last_opened_unix" | "first_indexed_unix" | "mtime_unix"
>;

export type DocWord = { kind: "new" | "reading" | "read"; word: string };

/**
 * The one word a row says about its document, or nothing. A document that was never opened says nothing: most of a
 * library is that, and a word on every row is a word on none. `since` is the last visit; without one nothing is new.
 */
export function docWord(d: ReadFacts, since: number | null): DocWord | null {
  if (d.read_state === "read") return { kind: "read", word: "read" };
  const pct = Math.round(d.read_pct ?? 0);
  if (d.read_state === "in_progress") return { kind: "reading", word: pct > 0 ? `reading ${pct} %` : "reading" };
  if (since === null || d.last_opened_unix != null) return null;
  const arrived = d.first_indexed_unix ?? d.mtime_unix;
  return arrived != null && arrived > since ? { kind: "new", word: "new" } : null;
}

const MONTHS = [
  "January", "February", "March", "April", "May", "June", "July",
  "August", "September", "October", "November", "December",
];

/** "today", "yesterday", "3 days ago", then the date. Days are the reader's own calendar days. */
export function plainDay(unix: number | null | undefined, nowMs: number): string {
  if (unix == null) return "";
  const then = new Date(unix * 1000);
  const now = new Date(nowMs);
  const day = (d: Date) => Date.UTC(d.getFullYear(), d.getMonth(), d.getDate()) / 86_400_000;
  const ago = day(now) - day(then);
  if (ago <= 0) return "today";
  if (ago === 1) return "yesterday";
  if (ago < 7) return `${ago} days ago`;
  const date = `${then.getDate()} ${MONTHS[then.getMonth()]}`;
  return then.getFullYear() === now.getFullYear() ? date : `${date} ${then.getFullYear()}`;
}

/** "1 document", "1,298 documents". */
export function documents(n: number): string {
  return `${n.toLocaleString()} document${n === 1 ? "" : "s"}`;
}
