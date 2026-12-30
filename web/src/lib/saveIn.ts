// What a "save in" list says about its corpora: which belong to the project the person is at, and which somebody
// outside can see. The daemon says both (`GET /api/project-corpora`); a corpus without a mark is one kb knows nothing
// of, so nothing here calls a corpus private.

import type { ProjectHere } from "./projectHere";

type SaveIn = Pick<ProjectHere, "label" | "corpora" | "outside">;

/** The rows of the project first, in the project's order; the others stay as they were. */
export function saveInGroups<T extends { name: string }>(rows: readonly T[], corpora: readonly string[]): { mine: T[]; others: T[] } {
  const mine = corpora.map((name) => rows.find((k) => k.name === name)).filter((k): k is T => k !== undefined);
  return { mine, others: rows.filter((k) => !mine.includes(k)) };
}

/** The corpus of the project a list may start on: the first that nobody outside sees, as far as kb knows. */
export function firstToOffer(at: SaveIn): string | null {
  return at.corpora.find((name) => at.outside.every((o) => o.kb !== name)) ?? null;
}

/** The line under the list about the corpus that is chosen; "" when there is nothing to say. */
export function saveInText(kb: string, at: SaveIn): string {
  const said: string[] = [];
  if (at.corpora.includes(kb)) said.push(`Belongs to ${at.label}.`);
  const seen = at.outside.find((o) => o.kb === kb);
  if (seen?.public_repo) said.push("It is in a public repository.");
  if (seen?.readers) said.push("Reader links can show it to others.");
  if (seen?.guests) said.push("Guest keys can show it to outside agents.");
  return said.join(" ");
}

/** The mark beside the name in the list itself. */
export function outsideMark(kb: string, at: Pick<ProjectHere, "outside">): string {
  const seen = at.outside.find((o) => o.kb === kb);
  if (seen === undefined) return "";
  return seen.public_repo ? " (public)" : " (open outside)";
}
