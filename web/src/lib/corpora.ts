import type { CorpusKind } from "../api/generated/CorpusKind";
import { underPath } from "./navItems";

// For the person a corpus is a place of DOCUMENTS. Memories and sessions have
// their own pages, so their corpora are not mixed into the lists, the default
// or the search sections of corpora (#33). The daemon says what each corpus
// holds (`kind` on GET /api/kbs); every list goes through the helpers below, so
// there is one answer. For display only: nothing here decides access.

/** The fields of a `/api/kbs` row these helpers read. Partial, so a list of an older daemon fits too. */
export type CorpusRow = {
  name: string;
  kind?: CorpusKind;
  memory_scope?: string | null;
};

/** What a corpus holds. A daemon older than the field sends no `kind`: its memory scope is then the best sign. */
export function kindOf(k: CorpusRow): CorpusKind {
  return k.kind ?? (k.memory_scope ? "memory" : "documents");
}

/**
 * The corpora that hold documents, in the server's order. ALL rows when there
 * are none (one corpus that mixes everything, or an install with only memories
 * and sessions), so a list is never empty and there is always a place to save.
 */
export function documentCorpora<T extends CorpusRow>(kbs: readonly T[]): T[] {
  const docs = onlyDocumentCorpora(kbs);
  return docs.length > 0 ? docs : [...kbs];
}

/**
 * The corpora that hold documents and nothing else, for an action the daemon
 * refuses on any other kind. Empty when there are none.
 */
export function onlyDocumentCorpora<T extends CorpusRow>(kbs: readonly T[]): T[] {
  return kbs.filter((k) => kindOf(k) === "documents");
}

/**
 * Whether `name` is one of `documentCorpora`. True as well while the list is not
 * loaded and for an unknown name: what cannot be judged is never rewritten.
 */
export function isDocumentKb(name: string, kbs: readonly CorpusRow[] | undefined): boolean {
  if (!kbs || !kbs.some((k) => k.name === name)) return true;
  return documentCorpora(kbs).some((k) => k.name === name);
}

/** The corpus of a page whose address names none: the first one that holds documents. */
export function defaultKb(kbs: readonly CorpusRow[] | undefined): string | null {
  return kbs ? (documentCorpora(kbs)[0]?.name ?? null) : null;
}

/**
 * The first choice of a "save in" list: `wanted` when the list offers it, else
 * its first row. "" when the list is empty. A select must never start on a
 * value it does not offer: it would show one corpus and send another.
 */
export function offeredKb(rows: readonly CorpusRow[], wanted: string | null): string {
  return (rows.find((k) => k.name === wanted) ?? rows[0])?.name ?? "";
}

export type KindGroup<T> = { kind: CorpusKind; title: string; rows: T[] };

const KIND_TITLES: readonly [CorpusKind, string][] = [
  ["documents", "Documents"],
  ["files", "Files"],
  ["memory", "Memories"],
  ["sessions", "Sessions"],
];

/** Every row, under the heading of what it holds. Empty groups are left out. */
export function groupByKind<T extends CorpusRow>(kbs: readonly T[]): KindGroup<T>[] {
  return KIND_TITLES.map(([kind, title]) => ({
    kind,
    title,
    rows: kbs.filter((k) => kindOf(k) === kind),
  })).filter((g) => g.rows.length > 0);
}

/** Rows that carry only a corpus name, with what the kb list says each one holds. A name it does not know stays without. */
export function withKinds<T extends { name: string }>(
  rows: readonly T[],
  kbs: readonly CorpusRow[] | undefined,
): (T & { kind?: CorpusKind })[] {
  const kinds = new Map((kbs ?? []).map((k) => [k.name, kindOf(k)]));
  return rows.map((r) => ({ ...r, kind: kinds.get(r.name) }));
}

/** The pages that are not about a corpus of documents: Memory and everything under Worklog. */
export function outsideDocuments(pathname: string): boolean {
  return (
    pathname === "/memory" ||
    underPath(pathname, "/sessions") ||
    underPath(pathname, "/slates") ||
    underPath(pathname, "/replay") ||
    underPath(pathname, "/day")
  );
}

/** The Memory page showing what this memory corpus holds. */
export function memoryHref(row: CorpusRow): string {
  return row.memory_scope === "project"
    ? `/memory?scope=project&project=${encodeURIComponent(row.name)}`
    : "/memory?scope=global";
}
