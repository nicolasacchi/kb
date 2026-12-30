import type { SearchHit } from "../api/client";
import type { RecollectSessionOut } from "../api/generated/RecollectSessionOut";
import { kindOf, type CorpusRow } from "./corpora";
import { plainMarkdown } from "./plainMarkdown";

// The parts of the page Search. Documents, conversations and memories are never one list: each kind is asked by
// itself and has its own heading, in one fixed order (#11: a conversation is found, it is not ranked among documents).

/** What the page looks for. `all` is every kind, a few of each. */
export type Look = "all" | "documents" | "conversations" | "memories";

export const LOOKS: readonly { value: Look; label: string }[] = [
  { value: "all", label: "All" },
  { value: "documents", label: "Documents" },
  { value: "conversations", label: "Conversations" },
  { value: "memories", label: "Memories" },
];

/** `kind=` of the address. Anything else is All. */
export function lookOf(raw: string | null): Look {
  return LOOKS.find((l) => l.value === raw)?.value ?? "all";
}

/** The kinds this install has something for. Without the list of corpora only the documents are certain. */
export function looksOf(kbs: readonly CorpusRow[]): Look[] {
  const has = (kind: string) => kbs.some((k) => kindOf(k) === kind);
  const out: Look[] = ["all", "documents"];
  if (has("sessions")) out.push("conversations");
  if (has("memory")) out.push("memories");
  return out.length > 2 ? out : ["documents"];
}

/** How many rows of each part All shows. The others are one press away. */
export const SHOWN = { here: 8, elsewhere: 5, conversations: 3, memories: 3 } as const;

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

/** The words of a question that are worth marking: two letters or more. */
export function searchWords(query: string): string[] {
  return query
    .trim()
    .split(/\s+/)
    .filter((t) => t.length >= 2);
}

const LEAD = 60;
const LENGTH = 240;

/** `text` from a little before the first of `words`, so the place that matched is in the two lines a row has. */
export function aroundWords(text: string, words: readonly string[]): string {
  const lower = text.toLowerCase();
  const at = words.map((w) => lower.indexOf(w.toLowerCase())).filter((i) => i >= 0);
  const first = at.length > 0 ? Math.min(...at) : 0;
  let from = 0;
  if (first > LEAD) {
    const space = text.indexOf(" ", first - LEAD);
    from = space >= 0 && space < first ? space + 1 : first;
  }
  const cut = text.slice(from, from + LENGTH);
  return `${from > 0 ? "… " : ""}${cut}${from + LENGTH < text.length ? " …" : ""}`;
}

/** The line under a conversation's name: the text the words are in, else what you asked, else how it ended. */
export function conversationLine(s: RecollectSessionOut, query: string): string {
  const words = searchWords(query);
  const texts = [s.summary, s.first_user_prompt, s.outcome]
    .map((t) => plainMarkdown(t ?? ""))
    .filter((t) => t !== "" && t !== s.display_name);
  const holds = (t: string) => words.some((w) => t.toLowerCase().includes(w.toLowerCase()));
  const asked = plainMarkdown(s.first_user_prompt ?? "");
  const line = texts.find(holds) ?? texts.find((t) => t === asked) ?? texts[0] ?? "";
  return aroundWords(line, words);
}
