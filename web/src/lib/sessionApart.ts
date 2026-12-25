// Sessions started from the same brief open with the same words, so a list of
// them reads as one title repeated. For each such row this picks the first fact
// that is its own: the project folder, the branch, the first words where the
// prompts part, the last answer, and the short id when nothing else differs.
// Display only: it changes no order and no filter (invariant #11).

import { tellApart } from "@kb/ui/tellApart";
import type { SessionRow } from "../api/sessions";
import { plainMarkdown } from "./plainMarkdown";
import { sessionRowTitle } from "./sessionRowParts";

/** How many first characters two names must share to be told apart. */
export const SAME_START_CHARS = 48;
const HINT_MAX_CHARS = 48;

export type ApartItem = {
  id: string;
  /** The title the row prints. */
  name: string;
  folder?: string | null;
  branch?: string | null;
  prompt?: string | null;
  outcome?: string | null;
};

function clip(s: string): string {
  return s.length > HINT_MAX_CHARS ? `${s.slice(0, HINT_MAX_CHARS - 1).trimEnd()}…` : s;
}

/** For each text, what it says from the first word where the texts part; "" when it says nothing more. */
export function wordsWhereTheyPart(texts: readonly string[]): string[] {
  const words = texts.map((t) => t.trim().split(/\s+/));
  const first = words[0] ?? [];
  let same = 0;
  while (same < first.length && words.every((w) => w[same] === first[same])) same++;
  return words.map((w) => clip(w.slice(same).join(" ")));
}

/** Per item: null when its name is already its own, else the short text that tells it apart. */
export function apartHints(items: readonly ApartItem[]): (string | null)[] {
  const groups = new Map<string, number[]>();
  items.forEach((it, i) => {
    const start = it.name.slice(0, SAME_START_CHARS);
    const group = groups.get(start);
    if (group) group.push(i);
    else groups.set(start, [i]);
  });
  const parting = new Map<number, string>();
  for (const group of groups.values()) {
    if (group.length < 2) continue;
    const words = wordsWhereTheyPart(group.map((i) => items[i].prompt || items[i].name));
    group.forEach((i, n) => parting.set(i, words[n]));
  }
  // Nothing repeats: the common list costs one pass and no hint text.
  if (parting.size === 0) return items.map(() => null);
  return tellApart(
    items.map((it, i) => ({
      name: it.name,
      hints: parting.has(i)
        ? [
            it.folder || null,
            it.branch || null,
            parting.get(i) || null,
            it.outcome ? clip(plainMarkdown(it.outcome)) : null,
            `#${it.id.slice(0, 8)}`,
          ]
        : [],
    })),
    SAME_START_CHARS,
  );
}

/** The key one list row has in {@link sessionApartHints}. */
export const apartKey = (row: Pick<SessionRow, "kb" | "artifact_id">): string => `${row.kb}:${row.artifact_id}`;

/** {@link apartHints} over session rows, holding only the rows that need one. */
export function sessionApartHints(rows: readonly SessionRow[]): ReadonlyMap<string, string> {
  const hints = apartHints(
    rows.map((r) => ({
      id: r.session_id,
      name: sessionRowTitle(r).text,
      folder: r.folder,
      branch: r.git_branch,
      prompt: r.first_user_prompt,
      outcome: r.outcome,
    })),
  );
  const out = new Map<string, string>();
  rows.forEach((r, i) => {
    const hint = hints[i];
    if (hint) out.set(apartKey(r), hint);
  });
  return out;
}
