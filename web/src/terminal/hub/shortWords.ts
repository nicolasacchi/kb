// One short word for each terminal, for the narrowest left column: the word of its name that says most and fits. No
// two terminals have the same one, and a terminal keeps its word while its name is the same, for as long as the tab is
// open. Not stored: a reload starts from the names alone.

import { STARTING_TITLE } from "./autoName";
import type { HubRow } from "./termHub";

/** What a word is made from. */
export type WordRow = Pick<HubRow, "title" | "titleSource" | "project"> & {
  term: Pick<HubRow["term"], "id" | "started_unix" | "harness">;
};
/** A terminal's word and the name it was made for. */
export interface ShortWord {
  word: string;
  from: string;
}

/** The widest word, in em of its own size: 64 px at 13 px, less a little for a font wider than the table. */
export const WORD_EM = 4.7;

/** Words that say nothing about which terminal it is. */
const GLUE = new Set(
  (
    "a an and at by for from in into is it of on or the this that to with my our all new " +
    "un una uno il lo la le gli dei del della delle dal per con che nel nella su " +
    "les des une und der die das den ein eine los las una"
  ).split(" "),
);
/** What is asked for, not what it is about. */
const VERBS = new Set(
  (
    "fix add update make check review implement improve build run create change write read look find use continue " +
    "refactor investigate help clean remove move set get do try start finish work debug explain show let please can " +
    "correggi aggiungi aggiorna controlla fai crea sistema verifica scrivi cerca metti rivedi migliora cambia togli continua"
  ).split(" "),
);
/** The code a card's title starts with ("KB-12: ", with or without its emoji): omp puts one on every terminal. */
const CODE_RE = /^(?:\p{Emoji_Presentation}\uFE0F? )?[A-Z][A-Z0-9_-]*: (?=.*[\p{L}\p{N}])/u;
/** A word starts with a letter or a digit, so an ellipsis, a dash, an emoji or a bracket is none. */
const WORD_RE = /[\p{L}\p{N}][\p{L}\p{N}\p{M}'’]*/gu;

const WIDE: ReadonlyMap<string, number> = new Map([
  ..."ijlI'’".split("").map((c) => [c, 0.29] as const),
  ..."ftr".split("").map((c) => [c, 0.38] as const),
  ..."mM".split("").map((c) => [c, 0.89] as const),
  ..."wW".split("").map((c) => [c, 0.92] as const),
]);
const charEm = (c: string): number => {
  const known = WIDE.get(c);
  if (known !== undefined) return known;
  if (/\p{M}/u.test(c)) return 0;
  if (/[a-z0-9]/.test(c)) return 0.6;
  if (/\p{Script=Latin}/u.test(c)) return c === c.toLowerCase() ? 0.6 : 0.72;
  return 1;
};
/** About how wide `text` is, in em of semibold text. */
export const wordEm = (text: string): number => Array.from(text).reduce((n, c) => n + (c === " " ? 0.28 : charEm(c)), 0);

/** The start of `text` that fits in `em`. */
function cut(text: string, em: number): string {
  let out = "";
  for (const c of text) {
    if (wordEm(out + c) > em) break;
    out += c;
  }
  return out;
}

const big = (word: string): string => {
  const [c = "", ...rest] = Array.from(word);
  const up = c.toUpperCase();
  return Array.from(up).length === 1 ? up + rest.join("") : word;
};
const telling = (word: string): boolean => Array.from(word).length > 2 || /\p{N}/u.test(word) || word === word.toUpperCase();

/** The words a terminal may have, best first. The last ones have a number, so a free one is always found. */
function* wordsOf(row: WordRow): Generator<string> {
  // A name kb made up from the project, the program and the time says no more than the program does.
  const named = row.titleSource !== "fallback" && row.title !== STARTING_TITLE;
  const all = named ? (row.title.normalize("NFC").replace(CODE_RE, "").match(WORD_RE) ?? []) : [];
  const own = row.project.toLowerCase();
  const said = all.filter((w) => telling(w) && !GLUE.has(w.toLowerCase()));
  const about = said.filter((w) => !VERBS.has(w.toLowerCase()) && w.toLowerCase() !== own);
  const best = about.map(big).filter((w) => wordEm(w) <= WORD_EM);
  for (const w of about) best.push(cut(big(w), WORD_EM));
  if (best.length === 0) best.push(cut(big(said[0] ?? all[0] ?? (row.term.harness || "terminal")), WORD_EM));
  yield* best;
  for (let n = 2; ; n += 1) yield `${cut(best[0], WORD_EM - wordEm(` ${n}`))} ${n}`;
}

/**
 * A word for each row, no two the same. The order of `rows` does not matter: of two with equal names the one started
 * first has the word alone. `was` is the last answer: a terminal whose name is the same keeps what it had.
 */
export function pickWords(rows: readonly WordRow[], was: ReadonlyMap<string, ShortWord>): Map<string, ShortWord> {
  const out = new Map<string, ShortWord>();
  const taken = new Set<string>();
  const fresh: { row: WordRow; from: string }[] = [];
  for (const row of rows) {
    const from = JSON.stringify([row.titleSource === "fallback" ? "" : row.title, row.project, row.term.harness]);
    const had = was.get(row.term.id);
    if (had !== undefined && had.from === from && !taken.has(had.word)) {
      out.set(row.term.id, had);
      taken.add(had.word);
    } else {
      fresh.push({ row, from });
    }
  }
  fresh.sort((a, b) => a.row.term.started_unix - b.row.term.started_unix || (a.row.term.id < b.row.term.id ? -1 : 1));
  for (const { row, from } of fresh) {
    let word = "";
    for (word of wordsOf(row)) if (!taken.has(word)) break;
    out.set(row.term.id, { word, from });
    taken.add(word);
  }
  return out;
}

let last: ReadonlyMap<string, ShortWord> = new Map();

/** The words of the rows to draw now; asked again with the same rows it answers the same. */
export function shortWords(rows: readonly WordRow[]): ReadonlyMap<string, ShortWord> {
  // No row at all says nothing about the names (the list has not arrived): what is known stays.
  if (rows.length > 0) last = pickWords(rows, last);
  return rows.length > 0 ? last : new Map();
}

export function __resetShortWords(): void {
  last = new Map();
}
