import type { SearchHit } from "../api/client";
import type { FoundPost } from "../api/generated/FoundPost";
import { kindOf, type CorpusRow } from "./corpora";

// The parts of the page Search. Documents, conversations, memories and posts are never one list: each kind is asked by
// itself and has its own heading, in one fixed order (#11: a conversation is found, it is not ranked among documents).

/** What the page looks for. `all` is every kind, a few of each. */
export type Look = "all" | "documents" | "conversations" | "memories" | "boards";

export const LOOKS: readonly { value: Look; label: string }[] = [
  { value: "all", label: "All" },
  { value: "documents", label: "Documents" },
  { value: "conversations", label: "Conversations" },
  { value: "memories", label: "Memories" },
  { value: "boards", label: "Boards" },
];

/** `kind=` of the address. Anything else is All. */
export function lookOf(raw: string | null): Look {
  return LOOKS.find((l) => l.value === raw)?.value ?? "all";
}

/**
 * The kinds this install has something for. Without the list of corpora only the documents are certain. `boards`: null
 * while nobody has said whether there is one. It is then offered beside other kinds, so that the chips do not grow
 * under the eyes; where there are only documents it is not.
 */
export function looksOf(kbs: readonly CorpusRow[], boards: boolean | null): Look[] {
  const has = (kind: string) => kbs.some((k) => kindOf(k) === kind);
  const out: Look[] = ["all", "documents"];
  if (has("sessions")) out.push("conversations");
  if (has("memory")) out.push("memories");
  if (boards ?? out.length > 2) out.push("boards");
  return out.length > 2 ? out : ["documents"];
}

/** How many rows of each part All shows. The others are one press away. */
export const SHOWN = 3;

/** After this long a part that has not answered is one line, and the parts under it are shown. */
export const LATE_MS = 3_000;

/** The longest text that is looked for in conversations and on boards (docs/http-api.md, "One search, three questions"). */
const LONGEST = 500;
export const tooLong = (words: string): boolean => [...words].length > LONGEST;

/** A hit of an older daemon can come without its corpus. */
export const hitKb = (h: SearchHit): string => h.kb ?? "(unknown)";

/**
 * The hits of a wide search that are documents of another corpus. The daemon was told both; one that does not know the
 * words yet answers with everything, so it is said here too.
 */
export function documentsElsewhere(hits: readonly SearchHit[], kbs: readonly CorpusRow[], here: string | undefined): SearchHit[] {
  const kinds = new Map(kbs.map((k) => [k.name, kindOf(k)]));
  return hits.filter((h) => {
    const kind = kinds.get(hitKb(h)) ?? "documents";
    return h.kb !== here && (kind === "documents" || kind === "files");
  });
}

/** The memories of a wide search. One that was forgotten is still on disk, and is not shown. */
export function memoryHits(hits: readonly SearchHit[], kbs: readonly CorpusRow[]): SearchHit[] {
  const memory = new Set(kbs.filter((k) => kindOf(k) === "memory").map((k) => k.name));
  return hits.filter((h) => memory.has(hitKb(h)) && h.kb_status !== "forgotten");
}

/**
 * Those that hold a word that was searched, and those that are only near in meaning. The order inside each stays. Who
 * asked for the meaning alone gets them all as found.
 */
export function byWords(hits: readonly SearchHit[], meaningAlone: boolean): { found: SearchHit[]; near: SearchHit[] } {
  if (meaningAlone) return { found: [...hits], near: [] };
  return { found: hits.filter((h) => !h.by_meaning), near: hits.filter((h) => h.by_meaning) };
}

// --- the choices under Conversations -----------------------------------------------------------------------------

export type When = "today" | "yesterday" | "week" | "month";

export const WHENS: readonly { value: When; label: string }[] = [
  { value: "today", label: "Today" },
  { value: "yesterday", label: "Yesterday" },
  { value: "week", label: "Last 7 days" },
  { value: "month", label: "Last 30 days" },
];

export const whenOf = (raw: string | null): When | null => WHENS.find((w) => w.value === raw)?.value ?? null;

/** The time a message was said in, in whole days of this clock, today among them. */
export function whenRange(when: When | null, nowMs: number): { since_unix?: number; until_unix?: number } {
  if (when === null) return {};
  const now = new Date(nowMs);
  const day = (ago: number) => Math.floor(new Date(now.getFullYear(), now.getMonth(), now.getDate() - ago).getTime() / 1000);
  if (when === "yesterday") return { since_unix: day(1), until_unix: day(0) };
  return { since_unix: day({ today: 0, week: 6, month: 29 }[when]) };
}

// --- posts -------------------------------------------------------------------------------------------------------

const KIND_WORDS: Readonly<Record<FoundPost["kind"], string>> = {
  now: "status",
  warn: "warning",
  take: "work taken up",
  done: "done",
  hand: "handed over",
  ask: "question",
  answer: "answer",
  found: "found",
  idea: "idea",
  tried: "tried and failed",
  drop: "dropped a post",
  mark: "note",
};

/** What a post is, in plain words. */
export const postKind = (kind: FoundPost["kind"]): string => KIND_WORDS[kind] ?? kind;

const STATE_WORDS: Readonly<Record<FoundPost["state"], string>> = {
  open: "",
  answered: "answered",
  closed: "closed",
  replaced: "replaced",
  lapsed: "not finished",
  dropped: "dropped",
};

/** What became of it; "" for a post that stands on its board as it was written. */
export const postState = (p: Pick<FoundPost, "state" | "archived">): string =>
  (STATE_WORDS[p.state] ?? p.state) || (p.archived ? "archived" : "");

// --- one wrong letter -------------------------------------------------------------------------------------------

const plain = (s: string): string => s.normalize("NFKD").replace(/\p{M}/gu, "").toLowerCase();
const wordsIn = (s: string): string[] => s.match(/[\p{L}\p{N}]+/gu) ?? [];

/** How many letters to change, add or take away to make `b` of `a`; `most + 1` when it is more than `most`. */
function letters(a: string, b: string, most: number): number {
  if (Math.abs(a.length - b.length) > most) return most + 1;
  let row = Array.from({ length: b.length + 1 }, (_, i) => i);
  for (let i = 1; i <= a.length; i += 1) {
    const next = [i];
    for (let j = 1; j <= b.length; j += 1) {
      next.push(Math.min(row[j] + 1, next[j - 1] + 1, row[j - 1] + (a[i - 1] === b[j - 1] ? 0 : 1)));
    }
    if (Math.min(...next) > most) return most + 1;
    row = next;
  }
  return row[b.length];
}

const SHORTEST = 5;

/**
 * The question with one word written as `texts` write it, when a word of it is nearly one of theirs; null without one.
 * Only a proposal: the page never searches other words than were typed.
 */
export function nearWords(question: string, texts: readonly string[]): string | null {
  const theirs = new Map<string, string>();
  for (const w of texts.flatMap(wordsIn)) {
    const p = plain(w);
    if (p.length >= SHORTEST && !theirs.has(p)) theirs.set(p, w.toLowerCase());
  }
  for (const asked of wordsIn(question)) {
    const a = plain(asked);
    if (a.length < SHORTEST || theirs.has(a)) continue;
    const most = a.length >= 8 ? 2 : 1;
    let best: { word: string; off: number } | null = null;
    for (const [p, word] of theirs) {
      // The search finds a word by its beginning, so that is no other word.
      if (p.startsWith(a)) continue;
      const off = letters(a, p, most);
      if (off <= most && (best === null || off < best.off)) best = { word, off };
    }
    if (best !== null) return question.replace(asked, best.word);
  }
  return null;
}
