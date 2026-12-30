import { CONTAINS, READ } from "../components/library/ActiveFilters";
import { formatReadWindow } from "../components/search/temporalRange";
import type { SearchOptions } from "../api/client";

// The filters of the page Search, read from its address: what goes to the server, and what each is called in the row
// of filters in force. One reading of the address, so what is asked and what is shown cannot differ.

export type SearchFilters = Pick<
  SearchOptions,
  | "category"
  | "folder"
  | "tags"
  | "excludeTags"
  | "status"
  | "severity"
  | "caps"
  | "since"
  | "sinceField"
  | "read"
  | "session"
  | "list"
  | "readFrom"
  | "readTo"
>;

/** What takes every filter away. The words, the corpus and the kind stay. */
export const NO_SEARCH_FILTERS: Record<string, null> = {
  read: null,
  tags: null,
  exclude_tags: null,
  status: null,
  severity: null,
  caps: null,
  category: null,
  folder: null,
  since: null,
  since_field: null,
  session: null,
  list: null,
  read_from: null,
  read_to: null,
};

const csv = (v: string | null): string[] => (v ?? "").split(",").filter(Boolean);

export function searchFilters(params: URLSearchParams): SearchFilters {
  const one = (k: string) => params.get(k) || undefined;
  const many = (k: string) => {
    const all = csv(params.get(k));
    return all.length > 0 ? all : undefined;
  };
  const day = (k: string) => {
    const raw = params.get(k);
    return raw && Number.isFinite(Number(raw)) ? Number(raw) : undefined;
  };
  const since = one("since");
  return {
    category: one("category"),
    folder: one("folder"),
    tags: many("tags"),
    excludeTags: many("exclude_tags"),
    status: many("status"),
    severity: many("severity"),
    caps: many("caps"),
    since,
    sinceField: since ? (params.get("since_field") === "created" ? "created" : "modified") : undefined,
    read: many("read"),
    session: one("session"),
    list: one("list"),
    readFrom: day("read_from"),
    readTo: day("read_to"),
  };
}

/** A folder, a list and a session are of one corpus: no other can answer. */
export const ofOneCorpus = (f: SearchFilters): boolean => Boolean(f.folder || f.list || f.session);

const SINCE: Record<string, string> = {
  day: "in the last day",
  week: "in the last week",
  month: "in the last month",
  year: "in the last year",
};

export type ActiveSearchFilter = { key: string; label: string; off: Record<string, string | null> };

/** Every filter in force in plain words, each with what takes it away. */
export function activeSearchFilters(params: URLSearchParams): ActiveSearchFilter[] {
  const f = searchFilters(params);
  const out: ActiveSearchFilter[] = [];
  const each = (param: string, all: string[] | undefined, label: (v: string) => string) => {
    for (const v of all ?? []) {
      out.push({ key: `${param}:${v}`, label: label(v), off: { [param]: all?.filter((x) => x !== v).join(",") || null } });
    }
  };
  if (f.folder) out.push({ key: "folder", label: `Folder: ${f.folder}`, off: { folder: null } });
  each("tags", f.tags, (t) => `Tag: ${t}`);
  each("exclude_tags", f.excludeTags, (t) => `Not tag: ${t}`);
  each("read", f.read, (r) => READ[r] ?? r);
  if (f.since) {
    const made = f.sinceField === "created" ? "Made" : "Changed";
    out.push({ key: "since", label: `${made} ${SINCE[f.since] ?? `since ${f.since}`}`, off: { since: null, since_field: null } });
  }
  each("caps", f.caps, (c) => CONTAINS[c] ?? c);
  if (f.category) out.push({ key: "category", label: `Category: ${f.category}`, off: { category: null } });
  each("status", f.status, (s) => `Status: ${s}`);
  each("severity", f.severity, (s) => `Severity: ${s}`);
  if (f.list) out.push({ key: "list", label: "In one reading list", off: { list: null } });
  if (f.session) out.push({ key: "session", label: "Of one session", off: { session: null } });
  if (f.readFrom !== undefined || f.readTo !== undefined) {
    const window = formatReadWindow(f.readFrom, f.readTo);
    out.push({ key: "read_during", label: window.charAt(0).toUpperCase() + window.slice(1), off: { read_from: null, read_to: null } });
  }
  return out;
}
