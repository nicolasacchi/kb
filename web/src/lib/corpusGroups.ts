import { documentCorpora, kindOf, type CorpusRow } from "./corpora";

// What the corpus menu lists, and in which order. Pure: the menu draws exactly
// this, on the computer and on the phone (components/chrome/CorpusPicker.tsx).

/** The fields of a `/api/kbs` row the menu reads. Optional where an older daemon or a partial list may lack them. */
export type MenuCorpus = CorpusRow & {
  doc_count?: number;
  /** When the newest document arrived, unix seconds. */
  newest_doc_at?: number | null;
  /** The daemon indexes nothing new here (`kb pause`). */
  paused?: boolean;
};

export type CorpusGroups<T> = {
  /** The corpora of the project the person comes from (`lib/projectHere.ts`). Empty when there is none. */
  here: T[];
  /** The last ones chosen, newest first. */
  recent: T[];
  /** The ones that still receive documents, newest arrival first. With `small`, all the others by name. */
  active: T[];
  /** Quiet, empty or paused, and the files corpus last: behind one closed row. */
  more: T[];
  /** What holds memories or sessions. Not in the menu: only a search by name finds it. */
  elsewhere: T[];
  /** So few that nothing is hidden: `more` is empty. */
  small: boolean;
};

const RECENT_MAX = 5;
/** Up to this many, every corpus is listed. */
const SMALL_MAX = 8;
/** A corpus without a new document for this long is quiet. */
const QUIET_SECS = 60 * 24 * 60 * 60;

export function isEmptyCorpus(k: MenuCorpus): boolean {
  return k.doc_count === 0;
}

const byName = (a: CorpusRow, b: CorpusRow) => a.name.localeCompare(b.name);

/** `now` in unix seconds. A corpus is in one group only: the first that fits. */
export function corpusGroups<T extends MenuCorpus>(
  kbs: readonly T[],
  recentKbs: readonly string[],
  now: number,
  here: readonly string[] = [],
): CorpusGroups<T> {
  const places = documentCorpora(kbs);
  const listed = new Set(places);
  // The files corpus has no page of its own, so the menu keeps a way to it. It
  // is already in `places` when no corpus holds documents.
  const files = kbs.filter((k) => kindOf(k) === "files" && !listed.has(k));
  const small = places.length + files.length <= SMALL_MAX;

  const taken = new Set<T>();
  const named = (names: readonly string[], max = Infinity): T[] => {
    const out: T[] = [];
    for (const name of names) {
      const row = places.find((k) => k.name === name);
      if (!row || taken.has(row) || out.length >= max) continue;
      taken.add(row);
      out.push(row);
    }
    return out;
  };
  const hereRows = named(here);
  const recent = named(recentKbs, RECENT_MAX);

  const rest = places.filter((k) => !taken.has(k));
  const isActive = (k: T) =>
    !k.paused && !isEmptyCorpus(k) && k.newest_doc_at != null && now - k.newest_doc_at <= QUIET_SECS;
  const active = small
    ? [...rest.sort(byName), ...files]
    : rest.filter(isActive).sort((a, b) => (b.newest_doc_at ?? 0) - (a.newest_doc_at ?? 0) || byName(a, b));
  const more = small ? [] : [...rest.filter((k) => !isActive(k)).sort(byName), ...files];

  const inMenu = new Set([...places, ...files]);
  return {
    here: hereRows,
    recent,
    active,
    more,
    elsewhere: kbs.filter((k) => !inMenu.has(k)).sort(byName),
    small,
  };
}

/** The names that contain `text`; the ones that start with it come first. Order is kept otherwise. */
export function matchCorpora<T extends CorpusRow>(rows: readonly T[], text: string): T[] {
  const needle = text.trim().toLowerCase();
  const at = (k: T) => k.name.toLowerCase().indexOf(needle);
  return [...rows.filter((k) => at(k) === 0), ...rows.filter((k) => at(k) > 0)];
}

/** At least this many letters before Ctrl+K offers a corpus, and at most this many offers. */
const JUMP_MIN_CHARS = 2;
const JUMP_MAX = 3;

/**
 * The corpora Ctrl+K offers for what was typed: names that START with it. Not
 * "contains", on purpose: that would take Enter away from ordinary searches.
 * Corpora of documents only; Memory and Sessions are commands there.
 */
export function corpusJumps<T extends CorpusRow>(kbs: readonly T[] | undefined, text: string): T[] {
  const needle = text.trim().toLowerCase();
  if (!kbs || needle.length < JUMP_MIN_CHARS) return [];
  return documentCorpora(kbs)
    .filter((k) => k.name.toLowerCase().startsWith(needle))
    .slice(0, JUMP_MAX);
}
