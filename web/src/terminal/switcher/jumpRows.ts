// KEYJUMP: what the open list of terminals (`JumpList.tsx`) decides, as pure functions: which row is chosen when it
// opens, which rows a text finds, and the order and the numbers that hold while it is open.

import type { SwitcherGroup, SwitcherRow } from "./switcherModel";

/** The rows that have a number, and so a digit. */
export const NUMBERED = 9;

/**
 * The row chosen when the list opens: the terminal that was open before this one. When there was none, or it is not
 * listed any more, one that needs the operator, else the first that is not this one.
 */
export function openingChoice(rows: readonly SwitcherRow[], before: string | null): SwitcherRow | undefined {
  const others = rows.filter((r) => !r.current);
  return others.find((r) => r.id === before) ?? others.find((r) => r.asks) ?? others[0] ?? rows[0];
}

/** Without accents and capitals. */
export const fold = (s: string): string => s.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();

const wordsOf = (query: string): string[] => fold(query).split(/\s+/).filter((w) => w !== "");

/** Whether every word of `query` stands somewhere in `texts`. An empty query finds everything. */
export function finds(query: string, texts: readonly (string | null | undefined)[]): boolean {
  const words = wordsOf(query);
  if (words.length === 0) return true;
  const hay = fold(texts.filter((t) => !!t).join("\n"));
  return words.every((w) => hay.includes(w));
}

/** What a row is found by: its name, its project, its group and what its session is called. */
export function rowTexts(r: SwitcherRow): (string | null | undefined)[] {
  const { term, live } = r.hub;
  return [r.title, r.project, term.group_name, live?.name, live?.title, term.title];
}

/** The order of the rows and their numbers, as they were when the list opened. */
export interface HeldOrder {
  readonly groups: readonly { readonly key: string; readonly label: string; readonly ids: readonly string[] }[];
  readonly numbers: ReadonlyMap<string, number>;
}

/** The key of the group of terminals that started while the list is open. */
const STARTED = "started";
/** The key of the terminals of other windows: they have no numbers, and none of them has "just started". */
export const ELSEWHERE = "elsewhere";

/**
 * The order to go on with. The first one is the list's own; after that nothing moves: a terminal that ends keeps
 * its place and its number, and one that starts goes under all the others, without a number. Null while there is
 * nothing to order. The terminals elsewhere have no numbers, and one that joins them goes under them.
 */
export function holdOrder(held: HeldOrder | null, groups: readonly SwitcherGroup[]): HeldOrder | null {
  if (held === null) {
    const ids = groups.flatMap((g) => g.rows.map((r) => r.id));
    if (ids.length === 0) return null;
    const own = groups.filter((g) => g.key !== ELSEWHERE).flatMap((g) => g.rows.map((r) => r.id));
    return {
      groups: groups.map((g) => ({ key: g.key, label: g.label, ids: g.rows.map((r) => r.id) })),
      numbers: new Map(own.slice(0, NUMBERED).map((id, i) => [id, i + 1])),
    };
  }
  const known = new Set(held.groups.flatMap((g) => g.ids));
  const addedIn = (elsewhere: boolean): string[] =>
    groups.filter((g) => (g.key === ELSEWHERE) === elsewhere).flatMap((g) => g.rows.map((r) => r.id)).filter((id) => !known.has(id));
  const added = addedIn(false);
  const there = addedIn(true);
  if (added.length === 0 && there.length === 0) return held;
  const started = held.groups.find((g) => g.key === STARTED);
  const others = held.groups.find((g) => g.key === ELSEWHERE) ?? { key: ELSEWHERE, label: "Elsewhere", ids: [] };
  const before = [
    ...held.groups.filter((g) => g !== started && g.key !== ELSEWHERE),
    ...(others.ids.length + there.length === 0 ? [] : [{ ...others, ids: [...others.ids, ...there] }]),
  ];
  const last = [...(started?.ids ?? []), ...added];
  return {
    groups: last.length === 0 ? before : [...before, { key: STARTED, label: "Just started", ids: last }],
    numbers: held.numbers,
  };
}

/**
 * The rows as they are now, in the held order. `last` keeps what each one said last: a terminal that is not listed
 * any more has ended, and says so in its place. `others`: the rows that run and are not in `groups`, as one that was
 * taken out of this window's group meanwhile: it has not ended.
 */
export function inOrder(held: HeldOrder | null, groups: readonly SwitcherGroup[], last: Map<string, SwitcherRow>, others: readonly SwitcherRow[] = []): { key: string; label: string; rows: SwitcherRow[] }[] {
  if (held === null) return [];
  const now = new Map([...others, ...groups.flatMap((g) => g.rows)].map((r) => [r.id, r] as const));
  for (const [id, r] of now) last.set(id, r);
  const rowOf = (id: string): SwitcherRow | undefined => {
    const r = now.get(id) ?? last.get(id);
    return r === undefined || now.has(id) ? r : { ...r, run: "ended", asks: false, finished: false, headline: "" };
  };
  return held.groups
    .map((g) => ({ key: g.key, label: g.label, rows: g.ids.flatMap((id) => rowOf(id) ?? []) }))
    .filter((g) => g.rows.length > 0);
}
