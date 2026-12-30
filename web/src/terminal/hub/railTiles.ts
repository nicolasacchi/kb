// LISTMARKS — which terminals the mini rail draws a tile for, and what each
// tile says: two letters of the terminal's title and a hue of its project. A
// run state alone made every tile look the same. Pure: no React, no DOM, no
// clock, no storage.

import { fnv1a } from "../../lib/derive";
import { STARTING_TITLE } from "./autoName";
import type { HubRow } from "./termHub";

/** How many `--prov-hue-N` tokens every theme has (`PROV_HUES` in `@kb/ui/themes/derive`, held equal by the test). */
export const TILE_HUES = 8;

/** The colour token of a project's tiles: the same project is the same colour in every tab and after a reload. */
export function projectHue(project: string): string {
  return `var(--prov-hue-${fnv1a(project) % TILE_HUES})`;
}

/**
 * The ended rows that keep a tile of their own (the current terminal, one this tab holds, the one beside the
 * current one) and how many are folded into the one button.
 */
export function splitEnded(
  ended: readonly HubRow[],
  keep: { currentId: string | null; besideId: string | null; held: readonly string[] },
): { kept: HubRow[]; folded: number } {
  const kept = ended.filter(({ term: { id } }) => id === keep.currentId || id === keep.besideId || keep.held.includes(id));
  return { kept, folded: ended.length - kept.length };
}

/** What a tile's letters are made from. */
export type TileRow = Pick<HubRow, "title" | "titleSource" | "project"> & {
  term: Pick<HubRow["term"], "id" | "started_unix">;
};

/** A tile's letters and the name they were made for. */
export interface TileText {
  letters: string;
  from: string;
}

/** Words that say nothing about which terminal it is. */
const GLUE: ReadonlySet<string> = new Set([
  "a", "an", "and", "at", "by", "for", "from", "in", "into", "is", "of", "on", "or", "the", "to", "with",
]);
/** A word starts with a letter or a digit, so an ellipsis, a dash, an emoji or a bracket never gives a letter. */
const WORD_RE = /[\p{L}\p{N}][\p{L}\p{N}\p{M}'’]*/gu;
/**
 * The code a card's title starts with ("KB-12: ", with or without its emoji). omp puts one on every terminal,
 * and the terminals of a project share most of it, so the letters come from the text after it.
 */
const CODE_RE = /^(?:\p{Emoji_Presentation}\uFE0F? )?[A-Z][A-Z0-9_-]*: (?=.*[\p{L}\p{N}])/u;
const ALNUM = Array.from("23456789ABCDEFGHIJKLMNOPQRSTUVWXYZ01");

function wordsOf(text: string): string[] {
  const words = text.normalize("NFC").match(WORD_RE) ?? [];
  const telling = words.filter((w) => !GLUE.has(w.toLowerCase()));
  return telling.length > 0 ? telling : words;
}

/** A word's letters and digits, one capital each ("ß" would become two). */
const capitals = (word: string): string[] =>
  Array.from(word.replace(/[\p{M}'’]/gu, "")).map((c) => Array.from(c.toUpperCase())[0] ?? c);

/** The pairs a terminal may have, best first; the last ones are there so that a free one is always found. */
function* pairsOf(row: TileRow): Generator<string> {
  // A name kb made up from the project, the program and the time says no more than the project does.
  const named = row.titleSource !== "fallback" && row.title !== STARTING_TITLE;
  const words = [named ? row.title.replace(CODE_RE, "") : "", row.project, row.term.id].map(wordsOf).find((w) => w.length > 0) ?? ["T"];
  const [head = [], ...rest] = words.map(capitals);
  const first = head[0] ?? "T";
  const second = rest.map((w) => w[0] ?? "").filter((c) => c !== "");
  // Its first two words, or the start of its only one.
  yield `${first}${second[0] ?? head[1] ?? ""}`;
  // A twin: the initial of a later word that tells them apart, else a number.
  for (const c of second.slice(1)) yield `${first}${c}`;
  for (const a of [first, ...ALNUM]) for (const b of ALNUM) yield `${a}${b}`;
}

/**
 * Two letters for each row, no two rows the same. The order of `rows` does not matter: of two terminals with
 * equal initials the one started first has them, so a row that moves (it needs you) keeps its letters. `was`
 * is the last answer: a terminal whose name is the same keeps what it had when another one comes or goes.
 */
export function tileLetters(rows: readonly TileRow[], was: ReadonlyMap<string, TileText>): Map<string, TileText> {
  const out = new Map<string, TileText>();
  const taken = new Set<string>();
  const fresh: { row: TileRow; from: string }[] = [];
  for (const row of rows) {
    const from = JSON.stringify([row.titleSource === "fallback" ? "" : row.title, row.project]);
    const had = was.get(row.term.id);
    if (had !== undefined && had.from === from && !taken.has(had.letters)) {
      out.set(row.term.id, had);
      taken.add(had.letters);
    } else {
      fresh.push({ row, from });
    }
  }
  fresh.sort((a, b) => a.row.term.started_unix - b.row.term.started_unix || (a.row.term.id < b.row.term.id ? -1 : 1));
  for (const { row, from } of fresh) {
    let letters = "";
    for (letters of pairsOf(row)) if (!taken.has(letters)) break;
    out.set(row.term.id, { letters, from });
    taken.add(letters);
  }
  return out;
}
